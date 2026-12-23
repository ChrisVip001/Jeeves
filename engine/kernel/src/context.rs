//! Project only the request. The immutable transcript remains available for recovery.
use crate::Exchange;
use serde_json::Value;
use std::borrow::Cow;

/// The log reference must fit inside the retained head.
pub const OLD_OUTPUT_LIMIT: usize = 1600;
/// A preference under pressure, never a timer for discarding evidence.
const RECENT_GROUPS: usize = 6;

fn estimate_tokens(text: &str) -> u64 {
    (text.len() as u64).div_ceil(3)
}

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
        Window::new_with_keep(self.summarize_at.unwrap_or(self.input), self.keep_recent)
    }

    pub fn input_limit(self) -> u64 {
        self.input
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
    keep_recent: Option<u64>,
    folded: usize,
    recoverable: Box<dyn Fn(&str) -> bool + Send + Sync>,
}

impl Window {
    pub fn new(limit: u64) -> Self {
        Self::new_with_keep(limit, 0).with_default_recent()
    }

    pub fn new_with_keep(limit: u64, keep_recent: u64) -> Self {
        Self {
            limit,
            keep_recent: (keep_recent > 0).then_some(keep_recent),
            folded: 0,
            // Hosts opt in to recoverable log formats via `with_recovery`.
            recoverable: Box::new(|_| false),
        }
    }

    fn with_default_recent(mut self) -> Self {
        self.keep_recent = None;
        self
    }

    fn recent_cutoff(&self, history: &[Exchange<Value>], index: usize) -> usize {
        let Some(keep) = self.keep_recent else {
            return history[..=index]
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, g)| !g.observations.is_empty())
                .nth(RECENT_GROUPS - 1)
                .map_or(0, |(i, _)| i);
        };
        let mut used = 0u64;
        let mut cutoff = index;
        for (i, group) in history[..=index].iter().enumerate().rev() {
            let size = estimate_tokens(&group.reply.text)
                + group
                    .observations
                    .iter()
                    .map(|o| estimate_tokens(&o.output))
                    .sum::<u64>();
            if i != index && used.saturating_add(size) > keep {
                break;
            }
            used = used.saturating_add(size);
            cutoff = i;
        }
        cutoff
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
        let mut view = Cow::Borrowed(history);
        let mut end = 0;
        for (index, group) in history.iter().enumerate() {
            let reply = &group.reply;
            estimate = reply.usage.input.unwrap_or(estimate).saturating_add(
                reply
                    .usage
                    .output
                    .unwrap_or_else(|| estimate_tokens(&reply.text)),
            );
            for observation in &group.observations {
                estimate = estimate.saturating_add(estimate_tokens(&observation.output));
            }
            if estimate >= self.limit && !group.observations.is_empty() {
                // First clear the older recoverable results as a batch. Only
                // dip into recent groups if that did not free enough room.
                let recent = self.recent_cutoff(history, index);
                while end < index && (end < recent || estimate >= self.limit) {
                    estimate = estimate.saturating_sub(self.fold_group(&mut view, end));
                    end += 1;
                }
            }
        }
        // A previous explicit overflow may have needed a smaller projection.
        for i in end..self.folded.min(history.len()) {
            self.fold_group(&mut view, i);
        }
        self.folded = self.folded.max(end);
        view
    }

    /// Retry only when the provider refused the request and a smaller
    /// representation exists. Never drop the newest group or rerun a tool.
    pub fn on_overflow(&mut self, history: &[Exchange<Value>]) -> Option<Vec<Exchange<Value>>> {
        let end = history.iter().rposition(|g| !g.observations.is_empty())?;
        if end <= self.folded {
            return None;
        }
        let mut view = Cow::Borrowed(history);
        let mut reduced = false;
        for i in 0..end {
            let saved = self.fold_group(&mut view, i);
            reduced |= i >= self.folded && saved > 0;
        }
        if !reduced {
            return None;
        }
        self.folded = end;
        Some(view.into_owned())
    }

    /// Use the same byte estimate as view(). Never discount missing or
    /// unsuccessful logs. A single request copies history at most once.
    fn fold_group(&self, view: &mut Cow<'_, [Exchange<Value>]>, index: usize) -> u64 {
        let mut saved = 0u64;
        for j in 0..view[index].observations.len() {
            let output = &view[index].observations[j].output;
            if output.len() > OLD_OUTPUT_LIMIT + 64
                && output.chars().nth(OLD_OUTPUT_LIMIT + 64).is_some()
                && (self.recoverable)(output)
            {
                let shorter = shorten(output);
                saved = saved.saturating_add(
                    estimate_tokens(output).saturating_sub(estimate_tokens(&shorter)),
                );
                view.to_mut()[index].observations[j].output = shorter;
            }
        }
        saved
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Call, Observation, Reply, Usage};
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

    fn window(limit: u64) -> Window {
        Window::new(limit).with_recovery(|output| output.starts_with("exit 0\nfull log: "))
    }

    #[test]
    fn preserves_the_prefix_without_pressure() {
        let mut window = window(100_000);
        let mut history = vec![group("1", "ok".into()), group("2", receipt())];
        for n in 3..=30 {
            history.push(group(&n.to_string(), "more".into()));
            let view = window.view(&history);
            assert!(matches!(view, Cow::Borrowed(_)));
            assert!(view[1].observations[0].output.contains("CENTER"));
        }
    }

    #[test]
    fn pressure_spends_the_oldest_groups_before_the_recent_six() {
        let mut history: Vec<_> = (0..8).map(|i| group(&i.to_string(), receipt())).collect();
        // A non-tool exchange doesn't consume a place in the working set.
        let mut note = group("note", "".to_owned());
        note.observations.clear();
        note.reply.calls.clear();
        note.reply.state = json!({"role":"user","content":"new fact"});
        history.insert(4, note);
        history.last_mut().unwrap().reply.usage.input = Some(99_999);
        let mut w = window(100_000);
        let counts = |v: &[Exchange<Value>]| {
            v.iter()
                .flat_map(|g| &g.observations)
                .map(|o| o.output.contains("CENTER"))
                .collect::<Vec<_>>()
        };
        let retained = [false, false, true, true, true, true, true, true];
        for _ in 0..2 {
            let v = w.view(&history);
            assert_eq!(counts(&v), retained);
            assert_eq!(v[4].reply.state, history[4].reply.state);
        }
        assert_eq!(counts(&window(100_000).view(&history)), retained);
        assert_eq!(counts(&history), [true; 8]);
        // A provider refusal can still use the rest of the older results once.
        assert_eq!(
            counts(&w.on_overflow(&history).unwrap()),
            [false, false, false, false, false, false, false, true]
        );
        assert!(w.on_overflow(&history).is_none());
        assert_eq!(
            counts(&w.view(&history)),
            [false, false, false, false, false, false, false, true]
        );
    }

    #[test]
    fn unavailable_or_insufficient_old_logs_do_not_block_pressure_relief() {
        let mut history: Vec<_> = (0..7).map(|i| group(&i.to_string(), receipt())).collect();
        history[0].observations[0].output = receipt().replace("exit 0", "exit 1");
        history[6].reply.usage.input = Some(99_999);
        let view = window(100_000).view(&history);
        // The estimate exceeds the limit by slightly more than a single saving.
        let kept: Vec<_> = view
            .iter()
            .map(|g| g.observations[0].output.contains("CENTER"))
            .collect();
        assert_eq!(kept, [true, false, false, true, true, true, true]);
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
        let view = window(100_000).view(&history);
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
    fn default_window_without_recovery_never_folds_receipts() {
        let history = vec![group("a", receipt()), group("b", receipt())];
        let mut w = Window::new(100_000);
        assert!(w.on_overflow(&history).is_none());
        assert!(matches!(Window::new(1).view(&history), Cow::Borrowed(_)));
    }

    #[test]
    fn overflow_requires_a_new_reduction() {
        let history = vec![group("1", receipt()), group("2", receipt())];
        let mut w = window(100_000);
        assert!(w.on_overflow(&history[..1]).is_none());
        let short = group("0", format!("exit 0\nfull log: a\n{}", "中".repeat(650)));
        assert!(w.on_overflow(&[short, history[0].clone()]).is_none());
        let smaller = w.on_overflow(&history).unwrap();
        assert!(!smaller[0].observations[0].output.contains("CENTER"));
        assert!(smaller[1].observations[0].output.contains("CENTER"));
        assert!(w.on_overflow(&history).is_none());
        assert_eq!(
            smaller[0].observations[0].output,
            w.view(&history)[0].observations[0].output
        );
    }
}
