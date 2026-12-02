//! One admitted tool segment: start its calls, fill in calls whose task died, report results.
//!
//! The loop owns admission, checkpoints and the model-facing results; this module owns only
//! the mechanics of running a segment, so the decision flow in `run_inner` stays readable.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use jeeves_kernel::evidence::{ToolOutcome, ToolOutput, WebReceipt};
use jeeves_kernel::tool_port::{Access, Invocation, Notice, TurnOperations};
use jeeves_provider::ContentBlock;
use serde_json::Value;

use crate::{LoopEvent, Observer, ToolCheckpoint};

/// One call as the model asked for it: tool-use id, tool name, input.
pub(crate) type Call = (String, String, Value);

/// A finished call: its output, web receipt and duration in milliseconds.
pub(crate) type CompletedCall = (ToolOutput, Option<WebReceipt>, i64);

/// What each spawned task returns: its position in the segment plus the finished call.
pub(crate) type Joined = (usize, ToolOutput, Option<WebReceipt>, i64);

/// Announce and spawn every call in `segment`. Each call reports an uncertain outcome both
/// to `uncertain` and to the host's notice, and streams its output as `ToolDelta` events.
pub(crate) fn spawn_segment(
    segment: &[Call],
    operations: &[ToolCheckpoint],
    round_id: &str,
    turn: &TurnOperations,
    notify: Option<&Observer>,
    uncertain: &Arc<AtomicBool>,
) -> tokio::task::JoinSet<Joined> {
    for (id, name, input) in segment {
        if let Some(notify) = notify {
            notify(LoopEvent::ToolStart {
                tool_use_id: id.clone(),
                name: name.clone(),
                args: input.clone(),
            });
        }
    }
    let mut set = tokio::task::JoinSet::new();
    for (position, (id, name, input)) in segment.iter().enumerate() {
        let gateway = turn.gateway.clone();
        let uncertain = uncertain.clone();
        let host_notice = turn.on_uncertain.clone();
        let on_uncertain = Arc::new(move |reason: &str| {
            uncertain.store(true, Ordering::Release);
            if let Some(notice) = &host_notice {
                notice(reason);
            }
        });
        let on_delta = notify.cloned().map(|notify| {
            let id = id.clone();
            Arc::new(move |chunk: &str| {
                notify(LoopEvent::ToolDelta {
                    tool_use_id: id.clone(),
                    chunk: chunk.to_owned(),
                });
            }) as Notice
        });
        let call = Invocation {
            id: format!("{round_id}:{}", operations[position].position.key()),
            name: name.clone(),
            input: input.clone(),
            on_uncertain,
            on_delta,
        };
        set.spawn(async move {
            let started = Instant::now();
            let (output, receipt) = gateway.invoke(call).await;
            (
                position,
                output,
                receipt,
                started.elapsed().as_millis() as i64,
            )
        });
    }
    set
}

/// A tool task ended abnormally: every call without a result fails with `note`. When the
/// segment holds a mutation its effect is unknown, so the round is marked uncertain.
pub(crate) fn fail_unfinished(
    note: String,
    segment: &[Call],
    turn: &TurnOperations,
    uncertain: &AtomicBool,
    slots: &mut [Option<CompletedCall>],
) {
    if !segment
        .iter()
        .all(|(_, name, _)| turn.gateway.access(name) != Access::Mutation)
    {
        uncertain.store(true, Ordering::Release);
        if let Some(notice) = &turn.on_uncertain {
            notice(&note);
        }
    }
    for slot in slots.iter_mut().filter(|slot| slot.is_none()) {
        *slot = Some((ToolOutput::failure(note.clone()), None, 0));
    }
}

const LOCAL_FILE_MUTATIONS: [&str; 3] = ["write_file", "edit", "apply_patch"];

pub(crate) fn started_background_command(call: &ToolOutcome) -> bool {
    call.success && call.input["background"] == true
}

pub(crate) fn can_change_workspace(call: &ToolOutcome) -> bool {
    call.success
        && (LOCAL_FILE_MUTATIONS.contains(&call.name.as_str()) || call.name == "run_command")
}

pub(crate) fn passed_final_command(call: &ToolOutcome) -> bool {
    call.name == "run_command"
        && call.success
        && !started_background_command(call)
        && call.input["final_check"] == true
}

/// Whether an uncommitted checkpoint boundary can be settled by reading local files back.
pub(crate) fn local_mutation_confirmed(
    turn: &TurnOperations,
    segment: &[Call],
    calls: &[ToolOutcome],
) -> bool {
    let Some(probe) = &turn.mutation_probe else {
        return false;
    };
    segment
        .iter()
        .all(|(_, name, _)| LOCAL_FILE_MUTATIONS.contains(&name.as_str()))
        && calls.iter().all(|call| call.success)
        && segment.iter().all(|(_, name, input)| probe(name, input))
}

/// `Tool` events for the segment's calls not already reported as they finished.
pub(crate) fn report_unreported(
    notify: &Observer,
    calls: &[ToolOutcome],
    operations: &[ToolCheckpoint],
    reported: &[Option<ContentBlock>],
) {
    for ((call, op), already_reported) in calls.iter().zip(operations).zip(reported) {
        if already_reported.is_none() {
            notify(LoopEvent::Tool {
                tool_use_id: call.tool_use_id.clone(),
                name: call.name.clone(),
                args: op.input.clone(),
                output: call.output.clone(),
                success: call.success,
                duration_ms: call.duration_ms,
            });
        }
    }
}
