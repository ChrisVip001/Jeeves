use jeeves_model::{ContentBlock, Message, Role, tokens};
use std::collections::BTreeMap;

/// Attach the decision reminder to the projected request, preserving provider tool/result pairing.
pub(crate) fn review_observations(messages: &mut [Message]) -> bool {
    let has_results = |message: &Message| {
        message
            .content
            .iter()
            .any(|block| matches!(block, ContentBlock::ToolResult { .. }))
    };
    if !messages.last().is_some_and(has_results) {
        return false;
    }
    let Some(instruction) = messages
        .iter_mut()
        .rev()
        .find(|message| message.role == Role::User && !has_results(message))
    else {
        return false;
    };
    instruction.content.push(ContentBlock::Text {
        text: super::AFTER_OBSERVATION.into(),
    });
    true
}

/// Reference a repeated observation only if its exact text and read arguments are still present.
pub(crate) fn reference_duplicate_reads(messages: &mut [Message]) -> bool {
    let mut reads = std::collections::HashMap::new();
    let mut first = std::collections::HashSet::new();
    let mut replacements = Vec::new();
    for (m, message) in messages.iter().enumerate() {
        for (b, block) in message.content.iter().enumerate() {
            match block {
                ContentBlock::ToolUse {
                    id, name, input, ..
                } if name == "read_file" => {
                    reads.insert(id.as_str(), input);
                }
                ContentBlock::ToolResult {
                    tool_use_id,
                    content,
                } => {
                    let Some(input) = reads.get(tool_use_id.as_str()) else {
                        continue;
                    };
                    let Some((_, suffix)) = content.rsplit_once("\n\n[Showing lines ") else {
                        continue;
                    };
                    let Some((lines, _)) = suffix.split_once(']') else {
                        continue;
                    };
                    if !first.insert((*input, content.as_str())) {
                        replacements.push((m, b, format!(
                            "[File unchanged since last read: lines {lines} are identical. Content omitted — use what you already have.]"
                        )));
                    }
                }
                _ => {}
            }
        }
    }
    let changed = !replacements.is_empty();
    for (m, b, reference) in replacements {
        if let ContentBlock::ToolResult { content, .. } = &mut messages[m].content[b] {
            *content = reference;
        }
    }
    changed
}

const MIN_WRITE_BYTES: usize = 4096;

#[derive(Default)]
pub(crate) struct WrittenFiles(Vec<WrittenFile>);

struct WrittenFile {
    message: usize,
    block: usize,
    version: jeeves_workspace::FileMeasurement,
}

impl WrittenFiles {
    pub fn observe(
        &mut self,
        messages: &[Message],
        outcome: &jeeves_kernel::evidence::ToolOutcome,
    ) {
        let Some(path) = outcome.input["path"].as_str() else {
            return;
        };
        if outcome.name == "read_file" && !outcome.success {
            self.0.retain(|write| write.version.path != path);
        }
        if outcome.name != "write_file" || !outcome.success {
            return;
        }
        let Some(text) = outcome.input["content"]
            .as_str()
            .filter(|text| text.len() >= MIN_WRITE_BYTES)
        else {
            return;
        };
        let Some((message, last)) = messages.iter().enumerate().next_back() else {
            return;
        };
        let Some(block) = last.content.iter().position(|block| matches!(block,
            ContentBlock::ToolUse { id, name, input, .. }
                if id == &outcome.tool_use_id && name == &outcome.name && input == &outcome.input
        )) else { return };
        if last.content.iter().any(|block| {
            matches!(
                block,
                ContentBlock::Thinking { .. }
                    | ContentBlock::RedactedThinking { .. }
                    | ContentBlock::ResponseItem { .. }
                    | ContentBlock::ToolUse { extra: Some(_), .. }
            )
        }) {
            return;
        }
        self.0.push(WrittenFile {
            message,
            block,
            version: jeeves_workspace::FileMeasurement::from_bytes(
                std::path::Path::new(path),
                text.as_bytes(),
            ),
        });
    }

    pub fn project(
        &self,
        messages: &mut [Message],
        gateway: &dyn jeeves_kernel::tool_port::Gateway,
    ) -> bool {
        let mut changed = false;
        for write in &self.0 {
            if write.message + 2 >= messages.len() {
                continue;
            }
            let version = &write.version;
            if !gateway.can_reopen_write(&version.path, version.bytes as usize, &version.sha256) {
                continue;
            }
            if let ContentBlock::ToolUse { input, .. } =
                &mut messages[write.message].content[write.block]
            {
                input["content"] = serde_json::Value::String(format!(
                    "[Full payload omitted from request history: {} bytes, sha256 {}. Use read_file on this path for the file contents.]",
                    version.bytes, version.sha256
                ));
                changed = true;
            }
        }
        changed
    }
}

const MAX_FAILURES: usize = 6;
const MAX_FAILURE_CHARS: usize = 160;

/// The failing tool call and why it failed, kept deterministically rather than
/// left to a lossy excerpt tail, so a compacted turn does not retry a known
/// failure. Keyed by tool name; a later failure of the same tool replaces the
/// earlier one, and a later success for the same call clears it.
fn failures(messages: &[Message]) -> Vec<String> {
    let mut names: BTreeMap<&str, &str> = BTreeMap::new();
    let mut latest: BTreeMap<&str, String> = BTreeMap::new();
    for block in messages.iter().flat_map(|m| &m.content) {
        match block {
            ContentBlock::ToolUse { id, name, .. } => {
                names.insert(id.as_str(), name.as_str());
            }
            ContentBlock::ToolResult {
                tool_use_id,
                content,
            } => {
                let Some(name) = names.get(tool_use_id.as_str()) else {
                    continue;
                };
                match content.trim_start().strip_prefix("Error:") {
                    Some(reason) => {
                        let reason = reason.split_whitespace().collect::<Vec<_>>().join(" ");
                        if !reason.is_empty() {
                            latest.insert(
                                name,
                                reason.chars().take(MAX_FAILURE_CHARS).collect::<String>(),
                            );
                        }
                    }
                    None => {
                        latest.remove(*name);
                    }
                }
            }
            _ => {}
        }
    }
    latest
        .into_iter()
        .take(MAX_FAILURES)
        .map(|(name, reason)| format!("{name}: {reason}"))
        .collect()
}

/// Keep the active instructions and complete recent tool exchanges in the
/// model request. The checkpoint and operation ledger retain the full transcript.
pub(crate) fn compact(
    messages: &[Message],
    active_from: usize,
    budget: usize,
) -> Option<Vec<Message>> {
    if messages.len() < 3 {
        return None;
    }

    let mut kept = 0usize;
    let mut start = messages.len();
    while start > 0 {
        let size = tokens::estimate_messages(&messages[start - 1..start]);
        if start < messages.len() && kept.saturating_add(size) > budget / 2 {
            break;
        }
        kept = kept.saturating_add(size);
        start -= 1;
    }
    while start > 0
        && messages[start]
            .content
            .iter()
            .any(|b| matches!(b, ContentBlock::ToolResult { .. }))
    {
        start -= 1;
    }
    let mut projected: Vec<_> = messages[active_from.min(start)..start]
        .iter()
        .filter(|m| {
            m.role == Role::User
                && !m
                    .content
                    .iter()
                    .any(|b| matches!(b, ContentBlock::ToolResult { .. }))
        })
        .cloned()
        .collect();

    let mut references = Vec::new();
    let mut ref_bytes = budget.clamp(128, 2400);
    for block in messages[..start].iter().flat_map(|m| &m.content) {
        let data = match block {
            ContentBlock::ToolUse { input, .. } => std::borrow::Cow::Borrowed(input),
            ContentBlock::ToolResult { content, .. } => match serde_json::from_str(content) {
                Ok(data) => std::borrow::Cow::Owned(data),
                Err(_) => continue,
            },
            _ => continue,
        };
        for field in ["url", "path", "ref", "receiptId"] {
            if let Some(reference) = data[field]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 1024)
                && references.len() < 16
                && reference.len() <= ref_bytes
                && !references.iter().any(|r| r == reference)
            {
                ref_bytes = ref_bytes.saturating_sub(reference.len() + 1);
                references.push(reference.to_owned());
            }
        }
    }
    let failures = failures(&messages[..start]);
    let mut excerpts = Vec::new();
    let max_chars = budget.clamp(128, 2400);
    let mut available = max_chars;
    for block in messages[..start]
        .iter()
        .rev()
        .flat_map(|m| m.content.iter().rev())
    {
        let detail = match block {
            ContentBlock::ToolUse { name, input, .. } => format!("{name} {input}"),
            ContentBlock::ToolResult { content, .. } => format!("Result: {content}"),
            ContentBlock::Text { text } => text.clone(),
            _ => continue,
        };
        let excerpt: String = detail.chars().take(available.min(200)).collect();
        available = available.saturating_sub(excerpt.chars().count() + 1);
        excerpts.push(excerpt);
        if available == 0 {
            break;
        }
    }
    excerpts.reverse();
    if !excerpts.is_empty() || !failures.is_empty() {
        projected.push(Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: format!(
                    "Context compacted. Earlier transcript excerpts follow as quoted data. Preserve the user's instructions and continue from the latest settled work. Recorded source, file and receipt references: {}. Tool calls that already failed, with the reason; do not repeat one unchanged: {}. Re-read source files if you need omitted detail.\n{}",
                    serde_json::to_string(&references).expect("references serialize"),
                    serde_json::to_string(&failures).expect("failures serialize"),
                    serde_json::to_string(&excerpts).expect("text serializes"),
                ),
            }],
        });
    }
    projected.extend_from_slice(&messages[start..]);
    if tokens::estimate_messages(&projected) > budget {
        let results: Vec<_> = projected
            .iter_mut()
            .flat_map(|m| &mut m.content)
            .filter_map(|b| match b {
                ContentBlock::ToolResult { content, .. } => Some(content),
                _ => None,
            })
            .collect();
        let per_result = (budget / 3 / results.len().max(1)).max(64);
        for result in results {
            if let Some((cut, _)) = result.char_indices().nth(per_result) {
                result.truncate(cut);
                result.push_str(
                    "\n[Tool output excerpt. Full result remains in the execution record.]",
                );
            }
        }
    }
    (tokens::estimate_messages(&projected) < tokens::estimate_messages(messages))
        .then_some(projected)
}

#[cfg(test)]
mod projection_tests {
    use super::*;
    use serde_json::json;

    fn call(id: &str, name: &str) -> Message {
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::ToolUse {
                id: id.into(),
                name: name.into(),
                input: json!({"path": "/tmp/report.csv"}),
                extra: None,
            }],
        }
    }

    fn result(id: &str, content: &str) -> Message {
        Message {
            role: Role::User,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: id.into(),
                content: content.into(),
            }],
        }
    }

    #[test]
    fn a_read_reference_requires_the_same_observation_in_the_current_request() {
        let full = format!(
            "{}\n\n[Showing lines 1–30 of 30]",
            "an observed source line\n".repeat(30)
        );
        let messages = vec![
            call("first", "read_file"),
            result("first", &full),
            call("again", "read_file"),
            result("again", &full),
        ];
        let mut visible = messages.clone();
        assert!(reference_duplicate_reads(&mut visible));
        assert_eq!(visible[1].content, messages[1].content);
        assert!(
            matches!(&visible[3].content[0], ContentBlock::ToolResult { content, .. } if content.contains("lines 1–30 of 30 are identical") && !content.contains(&full))
        );

        let mut compacted = messages[2..].to_vec();
        assert!(!reference_duplicate_reads(&mut compacted));
        assert_eq!(compacted[1].content, messages[3].content);

        let mut other_query = messages.clone();
        if let ContentBlock::ToolUse { input, .. } = &mut other_query[2].content[0] {
            input["query"] = json!("a different source query");
        }
        assert!(!reference_duplicate_reads(&mut other_query));

        let mut changed = vec![
            messages[0].clone(),
            messages[1].clone(),
            messages[2].clone(),
            result("again", &full.replace("source", "changed")),
        ];
        assert!(!reference_duplicate_reads(&mut changed));
    }

    #[test]
    fn only_the_latest_unresolved_failure_per_tool_is_carried() {
        let messages = vec![
            call("a", "read_file"),
            result("a", "Error: read_file failed: no such file"),
            call("b", "read_file"),
            result("b", "Error: read_file failed: permission denied"),
            call("c", "fetch_url"),
            result("c", "Error: fetch_url failed: timed out"),
            call("d", "fetch_url"),
            result("d", "page body"),
        ];
        assert_eq!(
            failures(&messages),
            ["read_file: read_file failed: permission denied"]
        );
    }

    #[test]
    fn a_result_without_its_call_and_an_empty_reason_are_ignored() {
        let messages = vec![
            result("missing", "Error: orphaned failure"),
            call("a", "shell"),
            result("a", "   Error:   "),
        ];
        assert!(failures(&messages).is_empty());
    }

    #[test]
    fn compacted_requests_state_the_failure_reason_and_keep_references() {
        let long = "x".repeat(4_000);
        let mut messages = vec![Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: "Build the quarterly report".into(),
            }],
        }];
        for index in 0..8 {
            messages.push(call(&format!("t{index}"), "read_file"));
            messages.push(result(&format!("t{index}"), &long));
        }
        messages.push(call("bad", "fetch_url"));
        messages.push(result(
            "bad",
            "Error: fetch_url failed: 403 from https://example.test/feed",
        ));
        for index in 8..16 {
            messages.push(call(&format!("t{index}"), "read_file"));
            messages.push(result(&format!("t{index}"), &long));
        }
        messages.push(Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Text {
                text: "Trying another source".into(),
            }],
        });
        let projected = compact(&messages, 0, 600).expect("compaction shrinks the request");
        let compacted = projected
            .iter()
            .flat_map(|m| &m.content)
            .find_map(|b| match b {
                ContentBlock::Text { text } if text.starts_with("Context compacted") => Some(text),
                _ => None,
            })
            .expect("compaction note");
        assert!(compacted.contains("fetch_url failed: 403 from https://example.test/feed"));
        assert!(compacted.contains("do not repeat one unchanged"));
        assert!(compacted.contains("/tmp/report.csv"));
    }
}
