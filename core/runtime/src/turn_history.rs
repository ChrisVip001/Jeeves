use crate::events::EventOutlet;
use crate::turn_context::{PRELOOP_TIMEOUT, TurnStores};
use jeeves_context::budget_tokens;
use jeeves_model::{ContentBlock, Message, Resolved, Role};
use jeeves_protocol::{GoalRoundNotification, ServerNotification};

/// One full loop: retrieval gate → system prompt → sliding-window history → THE LOOP.
///
/// When the graph's front door is open, the `full_agent` node calls this function — the default path
/// without the graph and the path inside the graph **share the same implementation**, so the
/// "loop as node" can never drift from the "loop as default".
///
/// `inner` is the event outlet the node leaves for the loop: when running inside the graph, events must
/// leave through it so the engine can attach `node=full_agent`. `None` when there is no graph.
///
/// Turns force-kept on overflow retry: keep the newest two turns verbatim, fold the rest into the summary.
pub const FORCED_RETRY_TURNS: usize = 2;

/// Reserve for the summary section: the summary model's cap (700 tokens) + section header and headroom.
/// The summary is generated inside load_history; at budget time it does not exist yet, so it must be set aside up front.
pub const SUMMARY_RESERVE_TOKENS: usize = 800;

/// Is this error a "context overflow"? The loop wrapped the provider error in anyhow;
/// drill down one level here to recognize it — overflow is the only error worth "retry once after compaction".
pub fn is_context_overflow(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<jeeves_model::ProviderError>()
        .is_some_and(jeeves_model::ProviderError::is_context_overflow)
}

/// Emit one goal-loop notification (`GoalRound` is the only answer to "why another round ran").
pub fn notify_goal(
    sink: &dyn EventOutlet,
    turn_id: &str,
    round: i32,
    max_rounds: i32,
    status: &str,
    reason: &str,
) {
    sink.notification(ServerNotification::GoalRound(GoalRoundNotification {
        turn_id: turn_id.to_string(),
        round,
        max_rounds,
        status: status.to_string(),
        reason: reason.to_string(),
    }));
}

/// Take only the most recent N turns, plus a rolling summary.
///
/// Without a sliding window, a long session stuffs the entire history into the prompt every turn until
/// the context explodes; with only a sliding window, the squeezed-out part equals amnesia. So: the squeezed-out
/// What one turn's history (and its compaction) looked like — the numbers `traces/*.jsonl` wants.
///
/// All of them are "before/after" in **turns**, not tokens: what compaction actually decides is
/// how many turns survive, and the token estimate that drove that decision is already recorded
/// on the result (`estimatedInputTokens` / `observedInputTokens`).
#[derive(Debug, Clone, Copy, Default)]
pub struct HistoryStats {
    pub turns_total: usize,
    pub turns_kept: usize,
    pub compacted: bool,
}

/// The result of loading history: what goes into the prompt, the summary, and what it cost.
pub struct Loaded {
    pub messages: Vec<Message>,
    pub summary: Option<String>,
    pub stats: HistoryStats,
}

impl Loaded {
    /// No history (first turn / resume / compaction failed). Stats are zero, which is honest.
    pub fn empty() -> Self {
        Self {
            messages: Vec::new(),
            summary: None,
            stats: HistoryStats::default(),
        }
    }
}

/// old turns are handed to `compaction`, folded into one summary (fail-open; worst case a truncated excerpt),
/// stored with the session, and spliced into the system prompt every turn. Returns `(working memory, summary)`.
/// `token_budget` is the approximate token count this turn **may spend on history**; `window_override`
/// is the "force compaction after context overflow" path: it pins how many turns to keep, ignoring the budget.
pub async fn load_history(
    chat: &jeeves_state::Chat,
    resolved: &Resolved,
    session_id: &str,
    history_turns: i32,
    token_budget: usize,
    window_override: Option<usize>,
) -> Loaded {
    let pairs = match chat.session_history(session_id).await {
        Ok(pairs) => pairs,
        Err(error) => {
            eprintln!("(jeeves) history unavailable for this turn: {error}");
            Vec::new()
        }
    };
    let ceiling = history_turns.max(0) as usize;
    let window = match window_override {
        Some(forced) => forced,
        None => jeeves_memory::compaction::turns_that_fit(
            &pairs[pairs.len().saturating_sub(ceiling)..],
            token_budget,
        ),
    };

    let (summary, compacted) = jeeves_memory::compaction::refresh_with_status(
        chat,
        resolved.client.as_ref(),
        &resolved.small_model,
        session_id,
        &pairs,
        window,
    )
    .await
    .unwrap_or_else(|error| {
        eprintln!("(jeeves) rolling summary unavailable for this turn: {error}");
        (None, false)
    });

    let messages = pairs
        .iter()
        .rev()
        .take(window)
        .rev()
        .flat_map(|(user, assistant)| {
            vec![
                Message::user_text(user.clone()),
                Message {
                    role: Role::Assistant,
                    content: vec![ContentBlock::Text {
                        text: assistant.clone(),
                    }],
                },
            ]
        })
        .collect();
    Loaded {
        messages,
        summary,
        stats: HistoryStats {
            turns_total: pairs.len(),
            turns_kept: window,
            compacted,
        },
    }
}

/// After a turn: fold what the next turn will evict into the rolling summary now, in the
/// background, so that turn finds nothing newly evicted and makes no summary call before its own.
///
/// The next turn's real budget is not known yet (its soul, memory and tools are assembled then),
/// so this one is approximate: 90% of the budget minus the summary reserve. It can
/// only fold less than the turn would; the turn's own `refresh` covers the rest. Fail-open and
/// bounded; the monotonic save guard keeps a late run from undoing a newer summary.
pub async fn precompact<H: TurnStores + ?Sized>(host: &H, resolved: &Resolved, session_id: &str) {
    let settings = host.settings();
    let factor = host.chat().context_factor(session_id).await.unwrap_or(None);
    let budget = (budget_tokens(resolved, &settings, factor) as f64 * 0.9) as usize;
    let budget = budget.saturating_sub(SUMMARY_RESERVE_TOKENS).max(1024);
    let lock = host.session_write_lock(session_id);
    let _guard = lock.lock().await;
    let work = load_history(
        host.chat(),
        resolved,
        session_id,
        settings.history_turns,
        budget,
        None,
    );
    if tokio::time::timeout(PRELOOP_TIMEOUT, work).await.is_err() {
        eprintln!("(jeeves) background compaction timed out; the next turn compacts for itself");
    }
}

/// Fold what the tools did into the assistant text that gets written to `chat_log`.
///
/// This is the **only** trace of a tool call that survives into the next turn's history (the
/// conversation is text-level; tool_use/tool_result blocks are rebuilt per turn). So the line
/// has to carry three things: what ran, how much came back, and — when the output was spilled
/// to disk — **where to read it again**. Without the address a long task re-reads the same
/// files every turn, because the model can see it learned something but not what.
///
/// `spill_dir` (normally `<home>/spill`) closes the gap the in-turn spill leaves: a result
/// below that spill's threshold reached the model whole, so it carries no address — and after
/// folding only its first line would survive. Any such result longer than
/// [`FOLD_SPILL_CHARS`] is written out here so its line gains the same "full output at" address.
/// `None` folds without writing anything (the old behavior).
pub fn fold_tool_activity(
    reply: &str,
    calls: &[jeeves_kernel::evidence::ToolOutcome],
    spill_dir: Option<&std::path::Path>,
) -> String {
    if calls.is_empty() {
        return reply.to_string();
    }
    let summary = calls
        .iter()
        .map(|call| fold_one(call, spill_dir))
        .collect::<Vec<_>>()
        .join("; ");
    format!("{reply}\n[tools used: {summary}]")
}

/// The reply without trailing `[tools used: …]` lines the model wrote itself.
///
/// History shows that footer at the end of every earlier reply, so models copy it, sometimes
/// with a call from a previous turn. A copied footer misleads the user, and once folded the
/// stored reply carries two, which teaches the next turn the same habit. Only
/// [`fold_tool_activity`] writes the footer, from the calls that actually ran.
pub fn strip_echoed_footer(reply: &str) -> &str {
    let mut kept = reply.trim_end();
    loop {
        let start = kept.rfind('\n').map_or(0, |i| i + 1);
        let line = kept[start..].trim();
        if !(line.starts_with("[tools used:") && line.ends_with(']')) {
            return kept;
        }
        kept = kept[..start].trim_end();
    }
}

/// A result longer than this, with no spill address of its own, is spilled when folded.
///
/// The folded line keeps 160 characters of the first line; below ~2k the rest is a few lines
/// the model can cheaply re-run, and a file per tiny result would only litter `spill/`.
pub const FOLD_SPILL_CHARS: usize = 2_000;

/// One call, one line: `name(1.2k chars, full output at spill/20261112/exec-….txt: first line…)`.
pub(super) fn fold_one(
    call: &jeeves_kernel::evidence::ToolOutcome,
    spill_dir: Option<&std::path::Path>,
) -> String {
    let chars = call.output.chars().count();
    let first = call.output.lines().next().unwrap_or("").trim();
    let head = jeeves_model::truncate_chars(first, 160);
    let address = match spill_address(&call.output) {
        Some(address) => Some(address.to_string()),
        None if chars > FOLD_SPILL_CHARS => spill_dir.and_then(|dir| {
            let spilled = jeeves_workspace::spill::spill_text(dir, &call.output, "fold");
            if spilled.is_none() {
                eprintln!(
                    "(jeeves) could not keep the full output of {} ({chars} chars) for later turns; only its first line survives",
                    call.name
                );
            }
            spilled
        }),
        None => None,
    };
    match address {
        Some(address) => format!(
            "{}({} chars, full output at {address}; first line: {})",
            call.name, chars, head
        ),
        None => format!("{}({} chars: {})", call.name, chars, head),
    }
}

/// The spill address inside a tool result, if it carries one.
///
/// Parsed back out of the text instead of threaded through the loop: the text the model read
/// is exactly the text folded here, so there is one source of truth and no second field to
/// keep in sync (`jeeves_tools::spill` writes "... full output at <path>)").
pub(super) fn spill_address(output: &str) -> Option<&str> {
    /// The Chinese markers are still here on purpose: ledgers written before the wording was
    /// translated contain them, and a resume re-reads those rows.
    const MARKERS: &[&str] = &["完整输出在 ", "全量输出在 ", "full output at "];
    for marker in MARKERS {
        let Some(start) = output.rfind(marker) else {
            continue;
        };
        let rest = &output[start + marker.len()..];
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '）' || c == ')' || c == '，' || c == '。')
            .unwrap_or(rest.len());
        let address = rest[..end].trim();
        if !address.is_empty() {
            return Some(address);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(name: &str, output: &str) -> jeeves_kernel::evidence::ToolOutcome {
        jeeves_kernel::evidence::ToolOutcome {
            input: serde_json::Value::Null,
            success: true,
            tool_use_id: format!("tu-{name}"),
            name: name.to_string(),
            output: output.to_string(),
            duration_ms: 1,
            web_receipt: None,
        }
    }

    #[test]
    fn a_folded_call_says_what_ran_how_much_and_the_first_line() {
        let folded = fold_tool_activity(
            "I have read it.",
            &[outcome("read_file", "first line\nsecond line\nthird line")],
            None,
        );
        assert!(folded.contains("read_file"), "{folded}");
        assert!(folded.contains("chars"), "{folded}");
        assert!(
            folded.contains("first line"),
            "the first line has to survive: {folded}"
        );
        assert!(
            !folded.contains("second line"),
            "only the first line is kept; the body comes back through read_file: {folded}"
        );
    }

    #[test]
    fn a_spilled_result_keeps_the_address_to_read_it_again() {
        let output = "the first few lines\n…(90000 characters in total, truncated — 41 lines omitted; full output at spill/20261112/exec-101500-42.txt)\nthe last few lines";
        let folded = fold_tool_activity("done running.", &[outcome("run_command", output)], None);
        assert!(
            folded.contains("spill/20261112/exec-101500-42.txt"),
            "after folding, where to fetch it again has to remain: {folded}"
        );
        assert!(folded.contains("run_command"), "{folded}");
    }

    #[test]
    fn a_result_without_spill_does_not_invent_an_address() {
        let folded = fold_tool_activity("all right.", &[outcome("echo", "hi")], None);
        assert!(
            !folded.contains("the full thing is at"),
            "the Chinese spill marker must be gone: {folded}"
        );
        assert!(folded.contains("hi"), "{folded}");
    }

    #[test]
    fn a_medium_result_is_spilled_on_fold_so_later_turns_can_read_it_back() {
        let home = tempfile::tempdir().expect("temporary directory");
        let spill = home.path().join("spill");
        let body = format!(
            "fn main() {{\n{}}}\n",
            "    println!(\"a line the next turn needs\");\n".repeat(80)
        );
        assert!(body.chars().count() > FOLD_SPILL_CHARS);
        let folded = fold_tool_activity("read it.", &[outcome("read_file", &body)], Some(&spill));
        let address = folded
            .split("full output at ")
            .nth(1)
            .and_then(|rest| rest.split(';').next())
            .unwrap_or_else(|| panic!("the fold must carry an address: {folded}"));
        assert!(address.starts_with("spill/"), "relative to home: {address}");
        let kept = std::fs::read_to_string(home.path().join(address)).expect("spilled file");
        assert_eq!(kept, body, "the whole body is kept, byte for byte");
        assert!(folded.contains("first line: fn main() {"), "{folded}");
    }

    #[test]
    fn a_short_result_is_not_spilled_on_fold() {
        let home = tempfile::tempdir().expect("temporary directory");
        let spill = home.path().join("spill");
        let folded = fold_tool_activity("ok.", &[outcome("echo", "hi")], Some(&spill));
        assert!(!folded.contains("full output at"), "{folded}");
        assert!(
            !spill.exists(),
            "no file for a result the model can cheaply re-run"
        );
    }

    #[test]
    fn an_already_spilled_result_is_not_spilled_twice() {
        let home = tempfile::tempdir().expect("temporary directory");
        let spill = home.path().join("spill");
        let output = format!(
            "{}\n…(truncated; full output at spill/20261112/exec-101500-42.txt)",
            "x".repeat(3_000)
        );
        let folded = fold_tool_activity("done.", &[outcome("run_command", &output)], Some(&spill));
        assert!(
            folded.contains("spill/20261112/exec-101500-42.txt"),
            "the original address is kept: {folded}"
        );
        assert!(
            !spill.exists(),
            "no second copy of an output that already has a home"
        );
    }

    #[test]
    fn without_a_spill_dir_a_medium_result_folds_as_before() {
        let body = "y".repeat(3_000);
        let folded = fold_tool_activity("ok.", &[outcome("read_file", &body)], None);
        assert!(!folded.contains("full output at"), "{folded}");
    }

    #[test]
    fn no_tool_calls_leaves_the_reply_untouched() {
        assert_eq!(
            fold_tool_activity("just say one line", &[], None),
            "just say one line",
            "nothing to fold leaves it alone"
        );
    }

    #[test]
    fn a_footer_the_model_copied_from_history_is_dropped_before_folding() {
        let reply = "The edit was refused.\n[tools used: edit(40 chars: Error: Action denied or approval expired)]\n";
        let stripped = strip_echoed_footer(reply);
        assert_eq!(stripped, "The edit was refused.");
        let folded = fold_tool_activity(
            stripped,
            &[outcome(
                "edit",
                "Error: edit failed: notes.txt changed on disk",
            )],
            None,
        );
        assert_eq!(folded.matches("[tools used:").count(), 1, "{folded}");
        assert!(folded.contains("changed on disk"), "{folded}");
        assert!(!folded.contains("approval expired"), "{folded}");
    }

    #[test]
    fn only_trailing_footer_lines_are_dropped() {
        assert_eq!(
            strip_echoed_footer("a\n[tools used: x(1 chars: y)]\n[tools used: z(1 chars: w)]"),
            "a"
        );
        let quoted = "The footer looks like `[tools used: …]`.\nThat is all.";
        assert_eq!(strip_echoed_footer(quoted), quoted);
        assert_eq!(strip_echoed_footer("[tools used: x(1 chars: y)]"), "");
    }
}
