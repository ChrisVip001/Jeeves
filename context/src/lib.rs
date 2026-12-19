//! Project only the request. The immutable transcript remains available for recovery.
use agent_kernel::Exchange;
use serde_json::Value;
use std::borrow::Cow;

/// The log reference must fit inside the retained head.
pub const OLD_OUTPUT_LIMIT: usize = 1600;

fn shorten(text: &str) -> String {
    let count = text.chars().count();
    if count <= OLD_OUTPUT_LIMIT {
        return text.to_owned();
    }
    let head = OLD_OUTPUT_LIMIT / 2;
    let tail = OLD_OUTPUT_LIMIT - head;
    let left = text.char_indices().nth(head).unwrap().0;
    let right = text.char_indices().nth_back(tail - 1).unwrap().0;
    let omitted = count - OLD_OUTPUT_LIMIT;
    let marker = format!("\n…[{omitted} chars of earlier output omitted]…\n");
    if right - left <= marker.len() {
        return text.to_owned();
    }
    format!("{}{marker}{}", &text[..left], &text[right..])
}

/// A window is local to a single turn. Only pressure advances the compactable
/// prefix. Reconstruct earlier pressure points from the receipts after resume.
pub struct Window {
    limit: u64,
    folded: usize,
}

impl Window {
    pub fn new(limit: u64) -> Self {
        Self { limit, folded: 0 }
    }

    /// Prefer actual input usage. Account for new results not yet seen by the
    /// provider; without usage, accumulate an estimate from visible text.
    pub fn view<'a>(&mut self, history: &'a [Exchange<Value>]) -> Cow<'a, [Exchange<Value>]> {
        let mut estimate: u64 = 0;
        for (index, group) in history.iter().enumerate() {
            let reply = &group.reply;
            estimate = reply.usage.input.unwrap_or(estimate).saturating_add(
                reply
                    .usage
                    .output
                    .unwrap_or((reply.text.len() as u64).div_ceil(3)),
            );
            for observation in &group.observations {
                estimate = estimate.saturating_add((observation.output.len() as u64).div_ceil(3));
            }
            if estimate >= self.limit && !group.observations.is_empty() {
                self.folded = self.folded.max(index);
            }
        }
        project(history, self.folded)
    }

    /// Retry only when the provider refused the request and a smaller
    /// representation exists. Never drop the newest group or rerun a tool.
    pub fn on_overflow(&mut self, history: &[Exchange<Value>]) -> Option<Vec<Exchange<Value>>> {
        let end = history.iter().rposition(|g| !g.observations.is_empty())?;
        if end <= self.folded || !history[self.folded..end].iter().any(can_fold) {
            return None;
        }
        self.folded = end;
        Some(project(history, end).into_owned())
    }
}

fn recoverable(output: &str) -> bool {
    output.starts_with("exit 0\nfull log: ")
        && output.len() > OLD_OUTPUT_LIMIT + 64
        && output.chars().nth(OLD_OUTPUT_LIMIT + 64).is_some()
}

fn can_fold(group: &Exchange<Value>) -> bool {
    group.observations.iter().any(|o| recoverable(&o.output))
}

fn project(history: &[Exchange<Value>], end: usize) -> Cow<'_, [Exchange<Value>]> {
    let prefix = &history[..end.min(history.len())];
    if !prefix.iter().any(can_fold) {
        return Cow::Borrowed(history);
    }
    let mut view = Vec::with_capacity(history.len());
    for group in prefix {
        view.push(Exchange {
            reply: group.reply.clone(),
            observations: group
                .observations
                .iter()
                .map(|o| agent_kernel::Observation {
                    id: o.id.clone(),
                    output: if recoverable(&o.output) {
                        shorten(&o.output)
                    } else {
                        o.output.clone()
                    },
                })
                .collect(),
        });
    }
    view.extend_from_slice(&history[prefix.len()..]);
    Cow::Owned(view)
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_kernel::{Call, Observation, Reply, Usage};
    use serde_json::json;

    fn group(id: &str, output: String) -> Exchange<Value> {
        Exchange {
            reply: Reply {
                text: String::new(),
                calls: vec![Call {
                    id: id.into(),
                    name: "bash".into(),
                    arguments: json!({"command": "example"}),
                }],
                state: Value::Null,
                usage: Usage::default(),
            },
            observations: vec![Observation {
                id: id.into(),
                output,
            }],
        }
    }

    #[test]
    fn a_preview_preserves_unicode_and_never_expands_the_output() {
        let edge = "x".repeat(OLD_OUTPUT_LIMIT + 1);
        assert_eq!(shorten(&edge), edge);
        let text = format!("log\n{}middle{}end", "甲".repeat(900), "乙".repeat(900));
        let preview = shorten(&text);
        assert!(preview.starts_with("log\n甲") && preview.ends_with("乙end"));
        assert!(preview.contains("omitted") && !preview.contains("middle"));
    }

    fn receipt() -> String {
        format!(
            "exit 0\nfull log: $JEEVES_OUTPUTS/one.log\n{}CENTER{}",
            "a".repeat(7000),
            "b".repeat(7000)
        )
    }

    #[test]
    fn preserves_the_prefix_without_pressure() {
        let mut window = Window::new(100_000);
        let mut history = vec![group("1", "ok".into()), group("2", receipt())];
        for n in 3..=30 {
            history.push(group(&n.to_string(), "more".into()));
            let view = window.view(&history);
            assert!(matches!(view, Cow::Borrowed(_)));
            assert!(view[1].observations[0].output.contains("CENTER"));
        }
    }

    #[test]
    fn pressure_preserves_raw_data_latest_group_errors_and_replay_state() {
        let mut history = vec![
            group("1", receipt()),
            group("2", receipt().replace("exit 0", "exit 1")),
            group("3", "no log".repeat(500)),
            group("4", receipt()),
        ];
        history[0].reply.state = json!({"native":123});
        history[3].reply.usage.input = Some(99_999);
        let original = history[0].observations[0].output.clone();
        let view = Window::new(100_000).view(&history);
        assert!(view[0].observations[0].output.contains("omitted"));
        assert!(view[0].observations[0].output.contains("full log:"));
        assert_eq!(view[0].reply.state, history[0].reply.state);
        assert_eq!(view[0].observations[0].id, view[0].reply.calls[0].id);
        for (actual, expected) in view[1..].iter().zip(&history[1..]) {
            assert_eq!(
                actual.observations[0].output,
                expected.observations[0].output
            );
        }
        assert_eq!(history[0].observations[0].output, original);
    }

    #[test]
    fn overflow_requires_a_new_reduction() {
        let history = vec![group("1", receipt()), group("2", receipt())];
        let mut window = Window::new(100_000);
        assert!(window.on_overflow(&history[..1]).is_none());
        let short = group("0", format!("exit 0\nfull log: a\n{}", "中".repeat(650)));
        assert!(window.on_overflow(&[short, history[0].clone()]).is_none());
        let smaller = window.on_overflow(&history).unwrap();
        assert!(!smaller[0].observations[0].output.contains("CENTER"));
        assert!(smaller[1].observations[0].output.contains("CENTER"));
        assert!(window.on_overflow(&history).is_none());
        assert_eq!(
            smaller[0].observations[0].output,
            window.view(&history)[0].observations[0].output
        );
    }
}
