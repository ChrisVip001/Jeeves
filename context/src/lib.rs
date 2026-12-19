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

/// Resolve headroom once. A small declared capacity must still leave room
/// for input. Folding is local and does not imply a request for a summary.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    input: u64,
    pub reserve: u64,
    pub summarize_at: Option<u64>,
    pub keep_recent: u64,
}

impl Limits {
    pub fn new(
        capacity: u64,
        reserve: u64,
        enabled: bool,
        threshold: Option<u64>,
        keep_recent: u64,
    ) -> Self {
        let capacity = capacity.max(1);
        let reserve = reserve.min(capacity / 2);
        let input = capacity - reserve;
        let summarize_at = enabled.then(|| threshold.unwrap_or(input).clamp(1, input));
        Self {
            input,
            reserve,
            summarize_at,
            keep_recent,
        }
    }

    pub fn window(self) -> Window {
        // A lower explicit trigger also lets the free request projection
        // relieve pressure before the next turn would need a summary.
        Window::new(self.summarize_at.unwrap_or(self.input))
    }

    pub fn needs_summary(self, previous_input: u64, next: &str) -> bool {
        self.summarize_at.is_some_and(|limit| {
            let added = (next.chars().count() as u64).div_ceil(4) + 32;
            previous_input.saturating_add(added) >= limit
        })
    }
}

/// A window is local to a single turn. Only pressure advances the compactable
/// prefix. Reconstruct earlier pressure points from the receipts after resume.
pub struct Window {
    limit: u64,
    folded: usize,
    recoverable: Box<dyn Fn(&str) -> bool + Send + Sync>,
}

impl Window {
    pub fn new(limit: u64) -> Self {
        Self {
            limit,
            folded: 0,
            // Standalone callers retain the original wire convention.
            recoverable: Box::new(|output| output.starts_with("exit 0\nfull log: ")),
        }
    }

    /// The host knows which receipts have a usable backing log. No storage
    /// access or shell-specific status parsing in the projection algorithm.
    pub fn with_recovery(
        mut self,
        recoverable: impl Fn(&str) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.recoverable = Box::new(recoverable);
        self
    }

    pub fn reset(&mut self) {
        self.folded = 0;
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
        self.project(history, self.folded).0
    }

    /// Retry only when the provider refused the request and a smaller
    /// representation exists. Never drop the newest group or rerun a tool.
    pub fn on_overflow(&mut self, history: &[Exchange<Value>]) -> Option<Vec<Exchange<Value>>> {
        let end = history.iter().rposition(|g| !g.observations.is_empty())?;
        if end <= self.folded {
            return None;
        }
        let (Cow::Owned(view), true) = self.project(history, end) else {
            return None;
        };
        self.folded = end;
        Some(view)
    }

    fn project<'a>(
        &self,
        history: &'a [Exchange<Value>],
        end: usize,
    ) -> (Cow<'a, [Exchange<Value>]>, bool) {
        let mut view = Cow::Borrowed(history);
        let mut reduced_more = false;
        for (i, group) in history.iter().take(end).enumerate() {
            for (j, receipt) in group.observations.iter().enumerate() {
                let output = &receipt.output;
                if output.len() > OLD_OUTPUT_LIMIT + 64
                    && output.chars().nth(OLD_OUTPUT_LIMIT + 64).is_some()
                    && (self.recoverable)(output)
                {
                    reduced_more |= i >= self.folded;
                    view.to_mut()[i].observations[j].output = shorten(output);
                }
            }
        }
        (view, reduced_more)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_kernel::{Call, Observation, Reply, Usage};
    use serde_json::json;

    #[test]
    fn pressure_and_automatic_summaries_share_resolved_limits() {
        let off = Limits::new(8192, 16384, false, Some(1), 20000);
        assert_eq!(off.window().limit, 4096);
        assert!(!off.needs_summary(u64::MAX, "next"));
        for threshold in [None, Some(80_000)] {
            let auto = Limits::new(8192, 16384, true, threshold, 10);
            assert_eq!(auto.summarize_at, Some(auto.window().limit));
            assert!(!auto.needs_summary(4062, "短"));
            assert!(auto.needs_summary(4063, "短"));
        }
        let lower = Limits::new(8192, 2048, true, Some(512), 100);
        assert_eq!(lower.window().limit, 512);
        let tiny = Limits::new(1, u64::MAX, true, Some(0), 0);
        assert_eq!(tiny.summarize_at, Some(1));
        assert_eq!(tiny.window().limit, 1);
    }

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
    fn unavailable_backing_log_disables_reduction_and_identical_retries() {
        let history = vec![group("a", receipt()), group("b", receipt())];
        let mut window = Window::new(100_000).with_recovery(|_| false);
        assert!(window.on_overflow(&history).is_none());
        assert!(matches!(
            Window::new(1).with_recovery(|_| false).view(&history),
            Cow::Borrowed(_)
        ));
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
