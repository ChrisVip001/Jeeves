//! Evaluate a human-owned goal against the recorded conversation without tools.
use jeeves_model::{ContentBlock, CreateRequest, Message, Resolved};
use serde_json::{Value, json};

/// How many characters of transcript the judge may read at most (a cheap model, but not free).
pub(crate) const JUDGE_EXCHANGES: usize = 8;
const JUDGE_TRANSCRIPT_CHARS: usize = 8_000;
/// The judge's output cap: it should only return one JSON.
const JUDGE_MAX_TOKENS: i32 = 512;

/// The judge's one-sentence conclusion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judgement {
    pub ok: bool,
    pub impossible: bool,
    pub reason: String,
}

/// Ask the judge to look once. Failure is an `Err` (the caller stops continuing and **keeps the goal**).
pub async fn judge(
    resolved: &Resolved,
    condition: &str,
    transcript: &str,
) -> Result<Judgement, String> {
    let system = "You are deciding whether a long-running goal has been met. Apply ownerRevisions in order to the assignment. Use the assignment, the recorded exchanges and the current reply as evidence. If omitted history is needed to verify the goal, mark it unmet. You cannot call tools or do the work yourself.\nReply with one JSON object and nothing else:\n{\"ok\": bool, \"impossible\": bool, \"reason\": \"one sentence\"}\nok means the goal has been met; impossible means it cannot be done under the current conditions. They cannot both be true. reason states the evidence in one sentence, in English.";
    if transcript.chars().count() > JUDGE_TRANSCRIPT_CHARS {
        return Err("Conversation record exceeds the goal judge's evidence limit".into());
    }
    let user = format!("Goal: {condition}\n\nConversation record:\n{transcript}");

    let response = resolved
        .client
        .create(CreateRequest {
            reasoning: Default::default(),
            cache_prefix: None,
            model: resolved.small_model.clone(),
            system: Some(system.to_string()),
            messages: vec![Message::user_text(user)],
            tools: Vec::new(),
            max_tokens: JUDGE_MAX_TOKENS,
        })
        .await
        .map_err(|e| format!("the judge call failed: {e}"))?;

    let text = response
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    let json = jeeves_model::extract_json(&text).ok_or_else(|| {
        format!(
            "the judge returned no JSON: {}",
            text.chars().take(200).collect::<String>()
        )
    })?;
    let value: Value = serde_json::from_str(&json)
        .map_err(|e| format!("the judge's JSON could not be read: {e} ({json})"))?;

    let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let impossible = value
        .get("impossible")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let reason = value
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("(the judge gave no reason)")
        .to_string();

    if ok && impossible {
        return Ok(Judgement {
            ok: false,
            impossible: false,
            reason: format!(
                "the judge contradicted itself (ok and impossible both true); counting it as not met: {reason}"
            ),
        });
    }
    Ok(Judgement {
        ok,
        impossible,
        reason,
    })
}

/// Keep the assignment and candidate reply intact. Add complete exchanges, newest first
/// by priority and chronological in the record sent to the judge.
pub(crate) fn judge_transcript(
    assignment: &str,
    revisions: &[String],
    history: &[(String, String)],
    reply: &str,
) -> Result<String, String> {
    let encode = |start: usize| {
        let exchanges: Vec<_> = history[start..]
            .iter()
            .map(|(question, answer)| json!({"user": question, "assistant": answer}))
            .collect();
        json!({
            "assignment": assignment, "ownerRevisions": revisions, "reply": reply, "recentExchanges": exchanges,
            "earlierExchangesOmitted": start != 0,
        })
        .to_string()
    };
    let mut record = encode(history.len());
    if record.chars().count() > JUDGE_TRANSCRIPT_CHARS {
        return Err("Assignment and current reply exceed the goal judge's evidence limit".into());
    }
    for start in (history.len().saturating_sub(JUDGE_EXCHANGES)..history.len()).rev() {
        let candidate = encode(start);
        if candidate.chars().count() > JUDGE_TRANSCRIPT_CHARS {
            break;
        }
        record = candidate;
    }
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_an_oversized_current_reply_or_assignment_before_judging() {
        let oversized = "文".repeat(JUDGE_TRANSCRIPT_CHARS);
        assert!(judge_transcript("short", &[], &[], &oversized).is_err());
        assert!(judge_transcript(&oversized, &[], &[], "short").is_err());
    }

    #[test]
    fn keeps_at_most_eight_complete_exchanges_in_order() {
        let history: Vec<_> = (0..12)
            .map(|n| (format!("q{n}"), format!("a{n}")))
            .collect();
        let record: Value =
            serde_json::from_str(&judge_transcript("job", &[], &history, "done").unwrap()).unwrap();
        let exchanges = record["recentExchanges"].as_array().unwrap();
        assert_eq!(exchanges.len(), 8);
        assert_eq!(exchanges[0], json!({"user":"q4", "assistant":"a4"}));
        assert_eq!(exchanges[7], json!({"user":"q11", "assistant":"a11"}));
        assert_eq!(record["earlierExchangesOmitted"], true);
    }
}
