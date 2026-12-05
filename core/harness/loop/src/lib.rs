//! THE LOOP — observe → reason → act → repeat. This file is the whole trick.
//!
//! Every agent framework, stripped to the bone, is this loop plus more indirection:
//!
//! ```text
//! while not done:
//!     response = llm(messages, tools)     # reason
//!     if response wants tools:
//!         results = run(tool_calls)       # act
//!         messages += results             # observe
//!     else:
//!         done                            # reply to the human
//! ```
//!
//! The loop continues while the model requests tools or the user adds input.
//! Completion, cancellation, exhausted resources and stalled work end the loop.
//!
//! The observer is an enum of events, not a `(kind, dict)` — fields have types,
//! so a misspelled key is a compile-time error.

use std::sync::{Arc, Mutex};

use anyhow::Result;
use jeeves_kernel::tool_port::{Access, TurnOperations};
use jeeves_model::{
    ContentBlock, CreateRequest, CreateResponse, Message, Provider, Role, StopReason, TextSink,
    Usage,
};
use serde_json::Value;

pub mod budget;
mod dispatch;
use jeeves_kernel::evidence::ToolOutcome;
pub mod guard;
mod projection;

use budget::ToolResultBudget;
use guard::{GuardReport, StallGuard};

#[cfg(test)]
#[path = "guard_tests.rs"]
mod guard_tests;

#[cfg(test)]
#[path = "budget_tests.rs"]
mod budget_tests;

/// The turn's interrupt switch. `turn/interrupt` flips it down from another task;
/// the loop stands down at the next safe point (model call, or tool execution racing a select).
///
/// No tokio_util CancellationToken: one atomic bit plus a Notify is enough — not worth
/// pulling in a whole dependency for one flagpole.
#[derive(Debug, Default)]
pub struct Interrupt {
    cancelled: std::sync::atomic::AtomicBool,
    notify: tokio::sync::Notify,
}

impl Interrupt {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Flip the switch down. Flipping it again after cancel is idempotent.
    pub fn cancel(&self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Returns at the moment of cancellation. Suspends waiting for the notify otherwise.
    pub async fn wait(&self) {
        while !self.is_cancelled() {
            let notified = self.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

/// Words the human added **while this turn was already running**.
///
/// The loop folds them into the working memory at the next iteration boundary, so tools that
/// already ran stay run and their results stay valid — that is the whole difference between
/// steering and "cancel and start over". One list, two readers: the loop consumes what it has
/// not seen yet (`drain_pending`), app-server reads `all` afterwards to write the transcript,
/// so a message accepted right before the turn ended is still recorded rather than lost.
#[derive(Debug, Default)]
pub struct Steering {
    messages: Vec<String>,
    /// How many of `messages` the loop has already folded in. A counter, not `remove(0)`:
    /// app-server must still see the earlier ones when it writes the log.
    consumed: usize,
}

impl Steering {
    pub fn new() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self::default()))
    }

    /// Accept one addition. Called from another task (`turn/steer`), hence `&mut`.
    pub fn push(&mut self, text: impl Into<String>) {
        self.messages.push(text.into());
    }

    /// Everything not yet folded into the working memory, in arrival order.
    pub fn drain_pending(&mut self) -> Vec<String> {
        let pending = self.messages[self.consumed..].to_vec();
        self.consumed = self.messages.len();
        pending
    }

    fn has_pending(&self) -> bool {
        self.consumed < self.messages.len()
    }

    /// Everything ever accepted for this turn — the transcript writes all of it.
    pub fn all(&self) -> Vec<String> {
        self.messages.clone()
    }
}

/// Events the loop sends out. The gateway renders them, trace persists them —
/// neither needs to be wired into the loop's logic.
#[derive(Debug, Clone, PartialEq)]
pub enum LoopEvent {
    /// One model call completed.
    Llm {
        iteration: i32,
        stop_reason: StopReason,
        usage: Usage,
    },
    /// One delta of streamed text. Only appears when `on_text` is passed.
    Text { delta: String },
    /// One tool **started** (result not out yet — the Tool event comes later).
    ///
    /// `tool_use_id` is the id the model minted for this call. Several calls can be in flight
    /// at once (read-only ones share a batch), so it — not the name — is what a client keys
    /// on when it has to place an update on the right row.
    ToolStart {
        tool_use_id: String,
        name: String,
        args: Value,
    },
    /// Live output from a tool that is **still running** (`run_command` pipes its stdout).
    ///
    /// Progress only: the Tool event that follows carries the real, complete result, and that
    /// is what the model sees. A consumer that ignores this event loses nothing but liveness.
    ToolDelta { tool_use_id: String, chunk: String },
    /// One tool returned. Uncertain external effects report unsuccessful completion.
    Tool {
        tool_use_id: String,
        name: String,
        args: Value,
        output: String,
        success: bool,
        duration_ms: i64,
    },
}

/// Observer: every loop event passes through it. Arc instead of a reference,
/// so it can be moved together with `on_text` into a 'static closure.
pub type Observer = Arc<dyn Fn(LoopEvent) + Send + Sync>;

/// Check model proposals before they are recorded or dispatched. The extra usage is included in the turn.
pub trait ResponseCheck: Send {
    fn check<'a>(
        &'a mut self,
        response: &'a mut CreateResponse,
        remaining_tokens: Option<usize>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = CheckedResponse> + Send + 'a>>;
}

#[derive(Default)]
pub struct CheckedResponse {
    pub usage: Usage,
    pub refusal: Option<String>,
}

/// A host verdict on a settled workspace. Absence of proof means keep running.
pub type CompletionCheck = Arc<dyn Fn() -> CompletionCheckFuture + Send + Sync>;
pub type CompletionCheckFuture = std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send>>;

/// The owner's Stop hook: given the final answer and whether it already sent the model back
/// this turn, a reason to keep working, or `None` to let the turn end.
pub type StopHook = Arc<dyn Fn(String, bool) -> StopHookFuture + Send + Sync>;
pub type StopHookFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send>>;
/// How many times a Stop hook may send the model back in one turn. A hook that always says
/// "continue" must not keep a turn alive forever.
pub const MAX_STOP_CONTINUES: u32 = 3;

mod delivery;
pub use delivery::DeliveryCheck;

/// One boundary snapshot: the working memory as the model is about to be called again —
/// assistant thoughts, tool calls and their results all in `messages`, nothing half-done.
#[derive(Debug, Clone)]
pub struct ToolCheckpoint {
    pub position: jeeves_kernel::OperationPosition,
    pub proposed_only: bool,
    pub tool_use_id: String,
    pub tool: String,
    pub input: serde_json::Value,
    pub output: Option<jeeves_kernel::evidence::ToolOutput>,
}

/// The current tool batch only; prior conversation is never admitted as new work.
#[derive(Debug, Clone)]
pub struct Checkpoint {
    pub operations: Vec<ToolCheckpoint>,
    pub round_id: String,
    pub messages: Vec<Message>,
    /// Completed iterations so far (the tool round just fed back included).
    pub iterations: i32,
    /// Token usage spent so far (a resumed turn adds both halves up).
    pub usage: Usage,
}

/// The checkpoint outlet, called at each tool-results boundary. Awaiting on purpose:
/// the write must land **before** the next model call, or a crash loses exactly the
/// boundary it was supposed to save.
pub type CheckpointSink = Arc<
    dyn Fn(
            Checkpoint,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send>>
        + Send
        + Sync,
>;

/// Read authoritative owner instructions for the active Run at a model boundary.
pub type RevisionReader = Arc<
    dyn Fn() -> std::pin::Pin<
            Box<dyn std::future::Future<Output = anyhow::Result<Vec<String>>> + Send>,
        > + Send
        + Sync,
>;

/// Resume from a checkpoint: the loop continues an existing working memory instead of
/// assembling history + user message — finished tools are never re-run.
#[derive(Debug, Clone)]
pub struct Resume {
    pub operation_step: i32,
    pub round_id: String,
    pub messages: Vec<Message>,
    /// How many iterations were already completed before the crash.
    pub completed_iterations: i32,
    /// Token usage already spent before the crash.
    pub usage: Usage,
}

/// Where a resumed turn's own instruction sits in its restored working memory.
///
/// The turn's message is the newest user text (not a tool result) carrying it. The earliest
/// match would be an identical request from an older turn ("continue", "yes"), which made
/// compaction treat that whole stretch of history as this turn's active instructions.
fn active_start(messages: &[Message], user_message: &str) -> usize {
    if user_message.is_empty() {
        return 0;
    }
    messages
        .iter()
        .rposition(|m| {
            m.role == Role::User
                && !m
                    .content
                    .iter()
                    .any(|b| matches!(b, ContentBlock::ToolResult { .. }))
                && m.text().contains(user_message)
        })
        .unwrap_or(0)
}

#[derive(Debug, Clone)]
pub struct LoopResult {
    pub stop_reason: StopReason,
    pub token_budget_reached: bool,
    pub stop_detail: Option<String>,
    pub round_id: String,
    /// What the model says to the user.
    pub reply: String,
    pub tool_calls: Vec<ToolOutcome>,
    pub iterations: i32,
    /// Token usage for the whole turn (summed over every LLM call).
    pub usage: Usage,
    /// The full working memory — assistant thoughts, tool calls, tool results all in here;
    /// exactly what trace wants.
    pub messages: Vec<Message>,
    /// True when interrupted by `turn/interrupt`: reply holds text already streamed before
    /// the interrupt, not guaranteed complete.
    pub interrupted: bool,
    /// This turn's loop-guard tally (hit count, last note).
    pub guard: GuardReport,
    /// The **locally estimated** input tokens of the last request (0 = none sent yet).
    /// Only paired with the provider-reported `usage` to calibrate the next turn — not the ledger.
    pub estimated_input_tokens: usize,
    /// The **measured** input tokens of the last call (provider-reported prefill).
    /// Two numbers for the same request as `estimated_input_tokens`: dividing gives the error.
    pub observed_input_tokens: usize,
}

/// How many times one turn may ask the model to carry on after its reply hit the output limit.
/// Two, then the cut is reported: a reply that still does not fit needs a different plan.
const MAX_OUTPUT_CONTINUATIONS: u32 = 2;

/// Sent after a reply that hit the output limit, so the model finishes instead of the turn
/// ending on half an answer.
const CONTINUE_AFTER_LIMIT: &str = "(Your last reply hit the output token limit and was cut off; any tool call in it did not run.) \
Continue exactly where it stopped. Do not apologize, recap or repeat what you already wrote. \
If you were writing a large file or command, split the work into smaller pieces.";

/// Stands in for a cut-off reply that kept no text, so the transcript stays well formed.
const CUT_OFF_PLACEHOLDER: &str = "(This reply was cut off by the output limit.)";

const AFTER_OBSERVATION: &str = "\n\n[Runtime evidence check] What is still missing for the current request? \
Read a named source directly. Use its exact values and copy forward facts the user explicitly kept. \
When the requested facts, actions and checks are supported, deliver now in the exact requested format, including when reporting missing data. \
Only open another source for a specific missing fact, conflict or requested independent check. \
When the source is known, a broad search cannot replace reading that source. Complete any pending actions.";

/// Sent once per turn after the model ended its turn with no text and no tool call (a bare
/// thinking block, or nothing after a tool round), so the person is not left with an empty reply.
const ANSWER_AFTER_EMPTY: &str = "(Your last reply contained no visible text and no tool call, so the user saw nothing.) \
Reply to the user now in plain text. If tool results above already answer the request, report them; \
if something failed or is missing, say so.";

/// Replaces an empty reply's blank text in the transcript, so the nudge after it is well formed
/// (some wires reject an empty text block outright).
const EMPTY_PLACEHOLDER: &str = "(This reply had no visible text.)";

/// What the person sees when the model stays empty after the nudge.
const EMPTY_AFTER_NUDGE: &str = "(The model ended this turn without any text, even after being asked to answer. \
Try sending the request again, or switch to another model.)";

/// A tool-free reply can report progress when a turn exhausts its token budget.
const WRAP_UP_TOKENS: &str = "(Budget note: this turn's token budget is spent; the tools have been put away.)\
Answer in three sentences: what is done, where you are stuck, what you need from me next —\
and say plainly that the stop came from this turn's token budget (runtime.turn_token_budget), not from the work being finished.\
If you have not verified something, say you are unsure — do not invent results.";

pub struct Turn<'a> {
    pub client: &'a dyn Provider,
    pub model: &'a str,
    /// The **stable prefix** of the system prompt: soul, model identity, the method
    /// paragraph. Identical turn after turn within a session, so the provider's prompt
    /// cache can serve it at a fraction of the input price (Anthropic needs the explicit
    /// `cache_control` boundary; the wires with automatic caching just need it not to move).
    /// `None` = one undivided system prompt.
    pub system_prefix: Option<String>,
    /// The per-turn tail: clock (day granularity), todo list, memory hits, skill bodies,
    /// the rolling summary. It changes every turn by nature, so it stays outside the cache
    /// boundary — marking it would invalidate the prefix on every write.
    pub system: String,
    /// History from previous turns (sliding-window trimmed). The new message is appended at the end.
    pub history: Vec<Message>,
    pub user_message: String,
    /// Image blocks riding on this turn's user message (attachments, already read and
    /// base64'd by app-server). Empty = plain text turn, zero overhead. They ride only
    /// on the **first** user message — later rounds of the same turn carry tool results.
    pub user_images: Vec<ContentBlock>,
    pub operations: TurnOperations,
    pub run_limits: Option<budget::RunLimits>,
    pub context_budget: Option<usize>,
    pub context_window: Option<u32>,
    /// Catalog and operator ceiling. Fit against each request's actual projected input.
    pub max_tokens: i32,
    /// Cost cap for this turn in tokens (`runtime.turn_token_budget`). `None`/0 = off.
    ///
    /// The budget can reserve a final tool-free response.
    pub token_budget: Option<usize>,
    /// Budget for intra-turn tool results (off by default; see `budget.rs`).
    pub tool_result_budget: ToolResultBudget,
    /// Every event passes through it — the gateway renders, trace persists.
    /// Arc instead of a reference, so it can move with `on_text` into a 'static closure.
    pub observer: Option<Arc<dyn Fn(LoopEvent) + Send + Sync>>,
    /// Pass it for streaming: one callback per text chunk the model emits.
    /// Runs fine without it — the provider falls back to non-streaming.
    pub on_text: Option<TextSink>,
    /// Pass it to support interrupts: each model call and tool execution races "cancel".
    pub interrupt: Option<Arc<Interrupt>>,
    /// Called at each tool-results boundary — the durable "how far did this turn get".
    pub checkpoint: Option<CheckpointSink>,
    /// Durable user instructions in acceptance order for this Run.
    pub revisions: Option<RevisionReader>,
    /// Adds words to this turn mid-flight (`turn/steer`). `None` = no steering channel.
    pub steering: Option<Arc<Mutex<Steering>>>,
    /// Resume instead of starting fresh: `user_message`, `history` and `user_images` are
    /// ignored, the loop continues from the checkpointed working memory.
    pub resume: Option<Resume>,
}

/// Recovery sees only the prefix that has reached dispatch and the results already observed.
fn admitted_exchange(
    messages: &[Message],
    admitted: usize,
    results: &[ContentBlock],
) -> Vec<Message> {
    let mut snapshot = messages.to_vec();
    let mut remaining = admitted;
    snapshot
        .last_mut()
        .expect("assistant response")
        .content
        .retain(|block| {
            if matches!(block, ContentBlock::ToolUse { .. }) {
                if remaining == 0 {
                    return false;
                }
                remaining -= 1;
            }
            true
        });
    if !results.is_empty() {
        snapshot.push(Message {
            role: Role::User,
            content: results.to_vec(),
        });
    }
    snapshot
}

pub async fn run(turn: Turn<'_>) -> Result<LoopResult> {
    run_observed(turn, false, None, None, None, None).await
}

/// An external projector may retain observations and supply the owner-facing answer.
pub async fn run_observed(
    mut turn: Turn<'_>,
    external_projection: bool,
    response_check: Option<&mut dyn ResponseCheck>,
    completion: Option<CompletionCheck>,
    delivery: Option<DeliveryCheck>,
    stop: Option<StopHook>,
) -> Result<LoopResult> {
    if external_projection {
        turn.on_text = None;
    }
    let delayed = delivery
        .as_ref()
        .map(|_| (turn.on_text.clone(), turn.observer.clone()));
    if delayed.is_some() && (turn.on_text.is_some() || turn.observer.is_some()) {
        turn.on_text = Some(Arc::new(|_| {}));
    }
    let result = run_inner(
        turn,
        external_projection,
        external_projection,
        response_check,
        completion,
        delivery,
        stop,
    )
    .await?;
    if let Some((sink, observer)) = delayed
        && !result.interrupted
        && !result.reply.is_empty()
    {
        if let Some(sink) = sink {
            sink(&result.reply);
        }
        if let Some(observer) = observer {
            observer(LoopEvent::Text {
                delta: result.reply.clone(),
            });
        }
    }
    Ok(result)
}

fn add_usage(usage: &mut Usage, additional: Usage) {
    usage.incomplete |= additional.incomplete;
    usage.input_tokens += additional.input_tokens;
    usage.output_tokens += additional.output_tokens;
    usage.cache_read_input_tokens += additional.cache_read_input_tokens;
    usage.cache_creation_input_tokens += additional.cache_creation_input_tokens;
}

async fn run_inner(
    turn: Turn<'_>,
    answer_guarded: bool,
    retain_reads_on_provider_error: bool,
    mut response_check: Option<&mut dyn ResponseCheck>,
    completion: Option<CompletionCheck>,
    mut delivery: Option<DeliveryCheck>,
    stop: Option<StopHook>,
) -> Result<LoopResult> {
    let hold_text = delivery.is_some();
    let round_id = turn
        .resume
        .as_ref()
        .map_or_else(new_round_id, |r| r.round_id.clone());
    let notify: Option<Observer> = turn.observer.clone();
    let (mut messages, mut usage, completed_before) = match &turn.resume {
        Some(resume) => (
            resume.messages.clone(),
            resume.usage,
            resume.completed_iterations,
        ),
        None => {
            let mut messages = turn.history.clone();
            let mut user_content = vec![ContentBlock::Text {
                text: turn.user_message.clone(),
            }];
            user_content.extend(turn.user_images.iter().cloned());
            messages.push(Message {
                role: Role::User,
                content: user_content,
            });
            (messages, Usage::default(), 0)
        }
    };
    if let Some(checkpoint) = &turn.checkpoint {
        checkpoint(Checkpoint {
            round_id: round_id.clone(),
            messages: messages.clone(),
            iterations: completed_before,
            operations: Vec::new(),
            usage,
        })
        .await
        .map_err(jeeves_model::ProviderError::Api)?;
    }
    let active_from = if turn.resume.is_some() {
        active_start(&messages, &turn.user_message)
    } else {
        turn.history.len()
    };
    let mut context_budget = turn.context_budget;
    let token_ceiling = turn
        .token_budget
        .filter(|cap| *cap > 0)
        .into_iter()
        .chain(
            turn.run_limits
                .as_ref()
                .and_then(|limits| limits.tokens)
                .map(|cap| cap.max(0) as usize),
        )
        .min();
    let mut compaction_reported = false;
    let mut provider_needed_write_refs = false;
    let completed_tools = if turn.run_limits.is_some() && turn.resume.is_some() {
        messages
            .iter()
            .flat_map(|message| &message.content)
            .filter(|block| matches!(block, ContentBlock::ToolUse { .. }))
            .count()
    } else {
        0
    };
    let mut tool_calls: Vec<ToolOutcome> = Vec::new();
    let mut written_files = projection::WrittenFiles::default();
    let mut last_estimate = 0usize;
    let mut token_cache = jeeves_model::tokens::TokenCache::default();
    let system_tokens = jeeves_model::tokens::estimate_text(&turn.system)
        + turn
            .system_prefix
            .as_deref()
            .map(jeeves_model::tokens::estimate_text)
            .unwrap_or(0);
    let mut last_observed = 0usize;
    let mut sent_len = 0usize;
    let mut guard = StallGuard::new();

    let streamed: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
    let record: TextSink = {
        let streamed = streamed.clone();
        Arc::new(move |delta: &str| {
            if hold_text {
                return;
            }
            streamed
                .lock()
                .expect("the streamed lock should not be poisoned")
                .push_str(delta);
        })
    };

    let position_offset = turn.resume.as_ref().map_or(0, |resume| {
        resume
            .operation_step
            .saturating_sub(completed_before)
            .max(0)
    });
    let mut iterations = completed_before;
    let mut stalled_batches = 0;
    let mut continuations = 0u32;
    let mut continued_reply = String::new();
    let mut empty_nudged = false;
    let mut stop_continues = 0u32;
    let mut final_check_revisions = None;
    let stop_detail = 'round: loop {
        let iteration = iterations.saturating_add(1);
        if turn
            .interrupt
            .as_ref()
            .is_some_and(|cancel| cancel.is_cancelled())
        {
            return Ok(interrupted_result(Scene {
                round_id: round_id.clone(),
                streamed,
                tool_calls,
                iterations: iteration - 1,
                usage,
                messages,
                guard: GuardReport::close(&guard),
                estimated_input_tokens: last_estimate,
                observed_input_tokens: last_observed,
            }));
        }

        if let Some(reason) = turn
            .run_limits
            .as_ref()
            .and_then(|limits| limits.blocker(usage, completed_tools + tool_calls.len(), 0))
        {
            break reason;
        }

        if let Some(steering) = &turn.steering {
            let steered = steered_messages(steering);
            if !steered.is_empty() {
                final_check_revisions = None;
                delivery = None;
            }
            messages.extend(steered);
        }

        let spent = usage
            .input_tokens
            .max(0)
            .saturating_add(usage.output_tokens.max(0)) as usize;
        let revisions = match &turn.revisions {
            Some(read) => read().await?,
            None => Vec::new(),
        };
        if final_check_revisions
            .as_ref()
            .is_some_and(|seen| seen != &revisions)
        {
            final_check_revisions = None;
        }
        let finalizing = final_check_revisions.is_some()
            || delivery.as_ref().is_some_and(DeliveryCheck::awaiting_reply);
        let revision_message = (!revisions.is_empty()).then(|| Message::user_text(format!(
            "Owner revisions to this assignment, oldest first. Later instructions supersede earlier ones where they conflict.\n{}",
            serde_json::to_string(&revisions).expect("strings serialize")
        )));
        let mut request_messages = messages.clone();
        let after_observation =
            !finalizing && projection::review_observations(&mut request_messages);
        let trim = budget::trim_tool_results(
            &mut request_messages,
            Some(&turn.operations.spill_dir),
            &turn.tool_result_budget,
            &turn.operations.session_id,
        );
        let revision_tokens = jeeves_model::tokens::estimate_messages(revision_message.as_slice());
        let message_budget = context_budget.map(|budget| budget.saturating_sub(revision_tokens));
        let over_budget = message_budget.filter(|limit| {
            if token_cache.messages(&request_messages) <= *limit {
                return false;
            }
            let mut visible = request_messages.clone();
            !projection::reference_duplicate_reads(&mut visible)
                || token_cache.messages(&visible) > *limit
        });
        let mut tried_write_refs =
            finalizing || provider_needed_write_refs || over_budget.is_some();
        let projected_writes = !finalizing
            && tried_write_refs
            && written_files.project(&mut request_messages, turn.operations.gateway.as_ref());
        let mut projected = projected_writes
            || trim.trimmed > 0
            || revision_message.is_some()
            || finalizing
            || after_observation;
        if let Some(compacted) = over_budget
            .filter(|limit| !projected_writes || token_cache.messages(&request_messages) > *limit)
            .and_then(|limit| projection::compact(&request_messages, active_from, limit))
        {
            if !compaction_reported {
                eprintln!(
                    "(jeeves) compacting active model requests without discarding checkpoints"
                );
                compaction_reported = true;
            }
            request_messages = compacted;
            projected = true;
        }
        let schemas = if finalizing {
            Vec::new()
        } else {
            turn.operations.gateway.schemas()
        };
        let appended = token_cache.messages(messages.get(sent_len..).unwrap_or_default());
        let incremental_estimate =
            budget::next_input_tokens(last_observed, appended, last_estimate);
        let mut out_of_tokens;
        let mut recovered_overflow = false;
        let sampled = loop {
            let mut model_messages = request_messages.clone();
            let referenced_reads = projection::reference_duplicate_reads(&mut model_messages);
            model_messages.extend(revision_message.iter().cloned());
            let estimate =
                token_cache.messages(&model_messages) + system_tokens + token_cache.tools(&schemas);
            let next_input = if projected
                || referenced_reads
                || recovered_overflow
                || provider_needed_write_refs
            {
                estimate
            } else {
                incremental_estimate
            };
            out_of_tokens = budget::should_wrap_up(turn.token_budget, spent, next_input);
            let tools = if out_of_tokens {
                Vec::new()
            } else {
                schemas.clone()
            };
            if out_of_tokens {
                model_messages.push(Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: WRAP_UP_TOKENS.to_string(),
                    }],
                });
            }
            last_estimate = if out_of_tokens {
                token_cache.messages(&model_messages) + system_tokens
            } else {
                estimate
            };
            let fitted = budget::fit_output(turn.max_tokens, turn.context_window, last_estimate);
            let max_tokens = token_ceiling.map_or(fitted, |cap| {
                let remaining = cap.saturating_sub(spent).saturating_sub(last_estimate);
                (fitted as usize).min(remaining.max(16)) as i32
            });
            let request = CreateRequest {
                reasoning: Default::default(),
                cache_prefix: turn.system_prefix.clone(),
                model: turn.model.to_string(),
                system: Some(turn.system.clone()),
                messages: model_messages,
                tools,
                max_tokens,
            };
            let text_observer = if answer_guarded || hold_text {
                None
            } else {
                notify.clone()
            };
            match sample(&turn, request, text_observer, record.clone()).await {
                Some(Ok(response)) => break Some(response),
                Some(Err(error))
                    if error.is_context_overflow() && (iterations > 0 || turn.resume.is_some()) =>
                {
                    if !tried_write_refs {
                        tried_write_refs = true;
                        if written_files
                            .project(&mut request_messages, turn.operations.gateway.as_ref())
                        {
                            eprintln!(
                                "(jeeves) retrying provider overflow with references to verified workspace writes"
                            );
                            provider_needed_write_refs = true;
                            continue;
                        }
                    }
                    let current = token_cache.messages(&request_messages);
                    let budget = current / 2;
                    let compacted = (!recovered_overflow)
                        .then(|| {
                            projection::compact(
                                &request_messages,
                                active_start(&request_messages, &turn.user_message),
                                budget,
                            )
                        })
                        .flatten()
                        .filter(|projection| {
                            jeeves_model::tokens::estimate_messages(projection) < current
                        });
                    let Some(compacted) = compacted else {
                        break None;
                    };
                    eprintln!("(jeeves) compacted the active context after provider overflow");
                    context_budget = Some(budget);
                    request_messages = compacted;
                    recovered_overflow = true;
                }
                Some(Err(_)) if retain_reads_on_provider_error => {
                    break 'round "The model stopped before the round finished".into();
                }
                Some(Err(error)) => return Err(error.into()),
                None => {
                    return Ok(interrupted_result(Scene {
                        round_id: round_id.clone(),
                        streamed,
                        tool_calls,
                        iterations,
                        usage,
                        messages,
                        guard: GuardReport::close(&guard),
                        estimated_input_tokens: last_estimate,
                        observed_input_tokens: last_observed,
                    }));
                }
            }
        };
        let Some(mut response) = sampled else {
            break "The active context exceeded the model window after compaction. Completed work was saved".into();
        };

        iterations = iteration;
        add_usage(&mut usage, response.usage);
        last_observed = response.usage.prompt_size().max(0) as usize;
        sent_len = messages.len();
        if let Some(notify) = &notify {
            notify(LoopEvent::Llm {
                iteration,
                stop_reason: response.stop_reason,
                usage: response.usage,
            });
        }

        if let Some(read) = &turn.revisions
            && revisions != read().await?
        {
            eprintln!(
                "(jeeves) the owner revised the task while the model was responding; requesting a new decision"
            );
            continued_reply.clear();
            continue;
        }
        if finalizing && steering_pending(&turn) {
            continue;
        }
        let tools_allowed =
            !finalizing && !out_of_tokens && response.stop_reason != StopReason::MaxTokens;
        if tools_allowed && let Some(check) = response_check.as_deref_mut() {
            let remaining = token_ceiling.map(|cap| {
                cap.saturating_sub(
                    usage
                        .input_tokens
                        .max(0)
                        .saturating_add(usage.output_tokens.max(0)) as usize,
                )
            });
            let checked = check.check(&mut response, remaining);
            let checked = match &turn.interrupt {
                Some(cancel) => tokio::select! {
                    biased;
                    _ = cancel.wait() => continue 'round,
                    checked = checked => checked,
                },
                None => checked.await,
            };
            add_usage(&mut usage, checked.usage);
            if let Some(reason) = checked.refusal {
                break 'round reason;
            }
        }
        let uses = response.tool_uses();
        if tools_allowed
            && let Some(check) = &mut delivery
            && let Err(reason) = check.admit(&uses)
        {
            break 'round reason;
        }
        if tools_allowed
            && let Some(reason) = turn.run_limits.as_ref().and_then(|limits| {
                limits.blocker(usage, completed_tools + tool_calls.len(), uses.len())
            })
            && !uses.is_empty()
        {
            break reason;
        }
        let mut kept: Vec<ContentBlock> = response
            .content
            .iter()
            .filter(|block| tools_allowed || !matches!(block, ContentBlock::ToolUse { .. }))
            .cloned()
            .collect();
        let cut_off = response.stop_reason == StopReason::MaxTokens && !out_of_tokens;
        if cut_off && kept.is_empty() {
            kept.push(ContentBlock::Text {
                text: CUT_OFF_PLACEHOLDER.to_string(),
            });
        }
        messages.push(Message {
            role: Role::Assistant,
            content: kept,
        });

        if cut_off && continuations < MAX_OUTPUT_CONTINUATIONS {
            continuations += 1;
            continued_reply.push_str(&response.text());
            eprintln!(
                "(jeeves) the reply hit the output limit; asking the model to continue ({continuations}/{MAX_OUTPUT_CONTINUATIONS})"
            );
            messages.push(Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: CONTINUE_AFTER_LIMIT.to_string(),
                }],
            });
            continue;
        }

        if tools_allowed
            && uses.is_empty()
            && response.stop_reason == StopReason::EndTurn
            && turn.steering.as_ref().is_some_and(|steer| {
                steer
                    .lock()
                    .expect("the steering lock should not be poisoned")
                    .has_pending()
            })
        {
            continue;
        }
        let silent =
            (tools_allowed && uses.is_empty() && response.stop_reason == StopReason::EndTurn
                || finalizing && !out_of_tokens && !cut_off)
                && continued_reply.trim().is_empty()
                && response.text().trim().is_empty();
        if silent && !empty_nudged {
            empty_nudged = true;
            eprintln!("(jeeves) the model ended its turn with no text; asking it once to answer");
            if let Some(last) = messages.last_mut() {
                last.content.retain(
                    |block| !matches!(block, ContentBlock::Text { text } if text.trim().is_empty()),
                );
                last.content.push(ContentBlock::Text {
                    text: EMPTY_PLACEHOLDER.to_string(),
                });
            }
            messages.push(Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: ANSWER_AFTER_EMPTY.to_string(),
                }],
            });
            continue;
        }
        if uses.is_empty() || !tools_allowed {
            if let Some(check) = &mut delivery
                && (response.stop_reason == StopReason::EndTurn
                    || finalizing && response.stop_reason == StopReason::ToolUse)
                && tool_calls.iter().any(dispatch::can_change_workspace)
            {
                let can_repair = !out_of_tokens
                    && !tool_calls.iter().any(dispatch::started_background_command)
                    && !tool_calls.iter().any(|call| {
                        !call.success
                            && turn.operations.gateway.access(&call.name)
                                == jeeves_kernel::tool_port::Access::Mutation
                    });
                let inspection = check.inspect(can_repair);
                let verdict = match &turn.interrupt {
                    Some(cancel) => tokio::select! {
                        biased;
                        _ = cancel.wait() => continue 'round,
                        result = inspection => result,
                    },
                    None => inspection.await,
                };
                if steering_pending(&turn) {
                    continue 'round;
                }
                match verdict {
                    delivery::Verdict::Pass => eprintln!("(jeeves) file delivery format verified"),
                    delivery::Verdict::Incomplete(reason) => break 'round reason,
                    delivery::Verdict::Repair(reason) => {
                        eprintln!("(jeeves) file delivery requested one format repair: {reason}");
                        messages.push(Message::user_text(reason));
                        final_check_revisions = None;
                        continue 'round;
                    }
                }
            }
            if let Some(hook) = &stop
                && tools_allowed
                && !silent
                && !out_of_tokens
                && response.stop_reason == StopReason::EndTurn
            {
                let answer = format!("{continued_reply}{}", response.text());
                let asked = hook(answer, stop_continues > 0);
                let verdict = match &turn.interrupt {
                    Some(cancel) => tokio::select! {
                        biased;
                        _ = cancel.wait() => continue 'round,
                        verdict = asked => verdict,
                    },
                    None => asked.await,
                };
                if steering_pending(&turn) {
                    continue 'round;
                }
                if let Some(reason) = verdict {
                    if stop_continues < MAX_STOP_CONTINUES {
                        stop_continues += 1;
                        eprintln!(
                            "(jeeves) a Stop hook sent the model back to work ({stop_continues}/{MAX_STOP_CONTINUES}): {reason}"
                        );
                        messages.push(Message::user_text(format!(
                            "A lifecycle hook did not let the turn end yet: {reason}"
                        )));
                        continued_reply.clear();
                        final_check_revisions = None;
                        continue 'round;
                    }
                    eprintln!(
                        "(jeeves) a Stop hook asked to continue again after {MAX_STOP_CONTINUES} times; the turn ends anyway"
                    );
                }
            }
            let reply = if silent {
                eprintln!(
                    "(jeeves) the model stayed empty after the nudge; ending the turn with a notice"
                );
                EMPTY_AFTER_NUDGE.to_string()
            } else {
                format!("{continued_reply}{}", response.text())
            };
            return Ok(LoopResult {
                stop_reason: if finalizing && response.stop_reason == StopReason::ToolUse {
                    StopReason::EndTurn
                } else {
                    response.stop_reason
                },
                token_budget_reached: out_of_tokens,
                stop_detail: None,
                round_id: round_id.clone(),
                reply,
                tool_calls,
                iterations: iteration,
                usage,
                messages,
                interrupted: false,
                guard: GuardReport::close(&guard),
                estimated_input_tokens: last_estimate,
                observed_input_tokens: last_observed,
            });
        }

        let mut ids = std::collections::HashSet::new();
        if uses
            .iter()
            .any(|(id, _, _)| id.is_empty() || !ids.insert(*id))
        {
            anyhow::bail!("Duplicate or empty tool call identity");
        }
        let proposed = uses.len();
        let step = iteration
            .checked_add(position_offset)
            .ok_or_else(|| anyhow::anyhow!("Operation step exhausted"))?;
        let proposals: Vec<_> = uses
            .iter()
            .enumerate()
            .map(|(ordinal, (id, name, input))| ToolCheckpoint {
                position: jeeves_kernel::OperationPosition { step, ordinal },
                tool_use_id: (*id).to_owned(),
                tool: (*name).to_owned(),
                input: (*input).clone(),
                proposed_only: true,
                output: None,
            })
            .collect();
        let mut admitted = 0;
        let mut results = Vec::new();
        let mut progressed = false;
        let settled_from = tool_calls.len();
        let mut durable_batch = true;
        let uncertain = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let calls = uses
            .into_iter()
            .map(|(id, name, input)| (id.to_owned(), name.to_owned(), input.clone()));
        for segment in jeeves_kernel::effect::batches(calls, |(_, name, _)| {
            turn.operations.gateway.access(name) == Access::ConcurrentRead
        }) {
            if let Some(cancel) = turn.interrupt.as_ref()
                && cancel.is_cancelled()
            {
                return Ok(interrupted_result(Scene {
                    round_id: round_id.clone(),
                    streamed,
                    tool_calls,
                    iterations: iteration - 1,
                    usage,
                    messages,
                    guard: GuardReport::close(&guard),
                    estimated_input_tokens: last_estimate,
                    observed_input_tokens: last_observed,
                }));
            }

            let start = admitted;
            admitted += segment.len();
            let mut operations = proposals[start..admitted].to_vec();
            for operation in &mut operations {
                operation.proposed_only = false;
            }
            let checkpoint =
                |iterations, results: &[ContentBlock], operations: &[ToolCheckpoint]| {
                    turn.checkpoint.as_ref().map(|sink| {
                        sink(Checkpoint {
                            round_id: round_id.clone(),
                            messages: admitted_exchange(&messages, admitted, results),
                            iterations,
                            operations: operations.to_vec(),
                            usage,
                        })
                    })
                };
            let mut admissions = operations.clone();
            if admitted == segment.len() {
                admissions.extend_from_slice(&proposals[admitted..]);
            }
            let intent = jeeves_kernel::effect::DispatchIntent::record(async {
                if let Some(save) = checkpoint(iteration - 1, &results, &admissions) {
                    save.await?;
                }
                Ok::<_, String>(())
            })
            .await
            .map_err(jeeves_model::ProviderError::Api)?;
            let (mut set, attempt) = intent
                .invoke(async {
                    dispatch::spawn_segment(
                        &segment,
                        &operations,
                        &round_id,
                        &turn.operations,
                        notify.as_ref(),
                        &uncertain,
                    )
                })
                .await;
            let mut slots: Vec<Option<dispatch::CompletedCall>> = vec![None; segment.len()];
            let mut panic_note: Option<String> = None;
            let mut completed_reads = vec![None; segment.len()];
            loop {
                let next = match turn.interrupt.as_ref() {
                    Some(cancel) => tokio::select! {
                        _ = cancel.wait() => {
                            for (position, slot) in slots.iter().enumerate() {
                                if let (Some((output, receipt, duration_ms)), Some((id, name, input))) =
                                    (slot, segment.get(position))
                                {
                                    tool_calls.push(ToolOutcome {
                                        tool_use_id: id.clone(),
                                        name: name.clone(),
                                        input: input.clone(),
                                        output: output.text.clone(),
                                        success: output.success,
                                        duration_ms: *duration_ms,
                                        web_receipt: receipt.clone(),
                                    });
                                }
                            }
                            return Ok(interrupted_result(Scene {
                                round_id: round_id.clone(),
                                streamed,
                                tool_calls,
                                iterations: iteration - 1,
                                usage,
                                messages,
                                guard: GuardReport::close(&guard),
                                estimated_input_tokens: last_estimate,
                                observed_input_tokens: last_observed,
                            }));
                        }
                        next = set.join_next() => next,
                    },
                    None => set.join_next().await,
                };
                match next {
                    Some(Ok((position, output, receipt, duration_ms))) => {
                        if segment.len() > 1 {
                            let op = &mut operations[position];
                            op.output = Some(output.clone());
                            completed_reads[position] = Some(ContentBlock::ToolResult {
                                tool_use_id: op.tool_use_id.clone(),
                                content: output.text.clone(),
                            });
                            let ordered: Vec<_> = results
                                .iter()
                                .chain(completed_reads.iter().flatten())
                                .cloned()
                                .collect();
                            if let Some(save) =
                                checkpoint(iteration - 1, &ordered, std::slice::from_ref(op))
                            {
                                save.await.map_err(jeeves_model::ProviderError::Api)?;
                            }
                            if let Some(notify) = &notify {
                                notify(LoopEvent::Tool {
                                    tool_use_id: op.tool_use_id.clone(),
                                    name: op.tool.clone(),
                                    args: op.input.clone(),
                                    output: output.text.clone(),
                                    success: output.success,
                                    duration_ms,
                                });
                            }
                        }
                        slots[position] = Some((output, receipt, duration_ms));
                    }
                    Some(Err(e)) => {
                        panic_note = Some(format!("Error: the tool task ended abnormally: {e}"))
                    }
                    None => break,
                }
            }
            if let Some(note) = panic_note {
                dispatch::fail_unfinished(note, &segment, &turn.operations, &uncertain, &mut slots);
            }

            for (position, slot) in slots.into_iter().enumerate() {
                let Some((output, receipt, duration_ms)) = slot else {
                    continue;
                };
                let (id, name, input) = &segment[position];
                operations[position].output = Some(output.clone());
                let success =
                    output.success && !uncertain.load(std::sync::atomic::Ordering::Acquire);
                let output = output.text;
                let outcome = ToolOutcome {
                    tool_use_id: id.clone(),
                    name: name.clone(),
                    input: input.clone(),
                    output: output.clone(),
                    success,
                    duration_ms,
                    web_receipt: receipt,
                };
                written_files.observe(&messages, &outcome);
                tool_calls.push(outcome);
                let verdict = guard.observe(name, input, &output, success);
                progressed |= !verdict.is_stall();
                let for_model = guard::for_model(&output, name, input, &verdict);
                results.push(ContentBlock::ToolResult {
                    tool_use_id: id.clone(),
                    content: for_model,
                });
            }
            let unresolved = uncertain.load(std::sync::atomic::Ordering::Acquire);
            if !unresolved {
                let completed = if admitted == proposed {
                    iteration
                } else {
                    iteration - 1
                };
                if let Err(error) = attempt
                    .confirm(async {
                        if let Some(save) = checkpoint(completed, &results, &operations) {
                            save.await?;
                        }
                        Ok::<_, String>(())
                    })
                    .await
                {
                    durable_batch = false;
                    if segment.iter().all(|(_, name, _)| {
                        turn.operations.gateway.access(name) != Access::Mutation
                    }) {
                        return Err(jeeves_model::ProviderError::Api(error.0).into());
                    }
                    let reason = error.to_string();
                    eprintln!("(jeeves) {reason}");
                    uncertain.store(true, std::sync::atomic::Ordering::Release);
                    let segment_start = tool_calls.len() - segment.len();
                    let confirmed = dispatch::local_mutation_confirmed(
                        &turn.operations,
                        &segment,
                        &tool_calls[segment_start..],
                    );
                    if confirmed {
                        uncertain.store(false, std::sync::atomic::Ordering::Release);
                        for call in &mut tool_calls[segment_start..] {
                            call.success = true;
                        }
                        eprintln!(
                            "(jeeves) checkpoint persistence failed; local file mutation confirmed on disk; continuing"
                        );
                    } else {
                        if let Some(notice) = &turn.operations.on_uncertain {
                            notice(&reason);
                        }
                        for call in tool_calls.iter_mut().rev().take(segment.len()) {
                            call.success = false;
                        }
                    }
                }
            }
            if let Some(notify) = &notify {
                dispatch::report_unreported(
                    notify,
                    &tool_calls[tool_calls.len() - segment.len()..],
                    &operations,
                    &completed_reads,
                );
            }
            if uncertain.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
        }
        messages.push(Message {
            role: Role::User,
            content: results,
        });

        if uncertain.load(std::sync::atomic::Ordering::Acquire) {
            eprintln!("(jeeves) tool outcome unknown; stopping this round for reconciliation");
            return Ok(LoopResult {
                round_id: round_id.clone(),
                stop_reason: StopReason::UncertainEffect,
                token_budget_reached: false,
                stop_detail: None,
                reply:
                    "A tool's outcome is unknown. Reconcile the external state before continuing."
                        .into(),
                tool_calls,
                iterations: iteration,
                usage,
                messages,
                interrupted: false,
                guard: GuardReport::close(&guard),
                estimated_input_tokens: last_estimate,
                observed_input_tokens: last_observed,
            });
        }

        let settled = &tool_calls[settled_from..];
        let workspace_check = completion
            .as_ref()
            .filter(|_| delivery.is_none())
            .filter(|_| settled.iter().any(dispatch::can_change_workspace));
        let final_check = completion.is_none()
            && !answer_guarded
            && response_check.is_none()
            && turn.resume.is_none()
            && settled.last().is_some_and(dispatch::passed_final_command);
        if (workspace_check.is_some() || final_check)
            && durable_batch
            && settled.iter().all(|call| call.success)
            && !tool_calls.iter().any(dispatch::started_background_command)
            && !steering_pending(&turn)
        {
            if let Some(check) = workspace_check {
                let verified = match &turn.interrupt {
                    Some(cancel) => tokio::select! {
                        biased;
                        _ = cancel.wait() => continue 'round,
                        verified = check() => verified,
                    },
                    None => check().await,
                };
                if verified {
                    if let Some(read) = &turn.revisions
                        && revisions != read().await?
                    {
                        continue 'round;
                    }
                    if steering_pending(&turn)
                        || turn
                            .interrupt
                            .as_ref()
                            .is_some_and(|cancel| cancel.is_cancelled())
                    {
                        continue 'round;
                    }
                    let reply = "The workspace passed its configured acceptance check.".to_owned();
                    eprintln!("(jeeves) workspace acceptance passed after a settled tool batch");
                    messages.push(Message {
                        role: Role::Assistant,
                        content: vec![ContentBlock::Text {
                            text: reply.clone(),
                        }],
                    });
                    return Ok(LoopResult {
                        round_id: round_id.clone(),
                        stop_reason: StopReason::EndTurn,
                        token_budget_reached: false,
                        stop_detail: None,
                        reply,
                        tool_calls,
                        iterations: iteration,
                        usage,
                        messages,
                        interrupted: false,
                        guard: GuardReport::close(&guard),
                        estimated_input_tokens: last_estimate,
                        observed_input_tokens: last_observed,
                    });
                }
            } else {
                final_check_revisions = Some(revisions);
                eprintln!(
                    "(jeeves) final verification command passed; opening a reply without tools"
                );
            }
        }

        stalled_batches = if progressed { 0 } else { stalled_batches + 1 };
        if stalled_batches >= 3 {
            break "Tools kept returning the same results after repeated warnings. Work stopped for review".into();
        }
    };
    eprintln!("(jeeves) agent loop stopped: {stop_detail}");
    Ok(LoopResult {
        stop_reason: StopReason::Other,
        token_budget_reached: false,
        reply: format!("({stop_detail}.)"),
        stop_detail: Some(stop_detail),
        round_id,
        tool_calls,
        iterations,
        usage,
        messages,
        interrupted: false,
        guard: GuardReport::close(&guard),
        estimated_input_tokens: last_estimate,
        observed_input_tokens: last_observed,
    })
}

fn steering_pending(turn: &Turn<'_>) -> bool {
    turn.steering.as_ref().is_some_and(|steer| {
        steer
            .lock()
            .expect("the steering lock should not be poisoned")
            .has_pending()
    })
}

/// A round id unique within this host: pid, wall-clock nanos and a process-wide counter.
fn new_round_id() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "round-{}-{stamp}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

/// The user's mid-turn additions, drained in arrival order, as user messages.
fn steered_messages(steering: &Mutex<Steering>) -> Vec<Message> {
    steering
        .lock()
        .expect("the steering lock should not be poisoned")
        .drain_pending()
        .into_iter()
        .map(|text| Message {
            role: Role::User,
            content: vec![ContentBlock::Text { text }],
        })
        .collect()
}

async fn sample(
    turn: &Turn<'_>,
    request: CreateRequest,
    notify: Option<Observer>,
    record: TextSink,
) -> Option<std::result::Result<jeeves_model::CreateResponse, jeeves_model::ProviderError>> {
    let fut = match (turn.on_text.clone(), notify.clone()) {
        (Some(sink), Some(observer)) => {
            let (record, streamed_sink) = (record.clone(), sink.clone());
            let combined: TextSink = Arc::new(move |delta: &str| {
                record(delta);
                observer(LoopEvent::Text {
                    delta: delta.to_string(),
                });
                streamed_sink(delta);
            });
            turn.client.stream(request, combined)
        }
        (Some(sink), None) => {
            let (record, record_only) = (record.clone(), sink.clone());
            let chained: TextSink = Arc::new(move |delta: &str| {
                record(delta);
                record_only(delta);
            });
            turn.client.stream(request, chained)
        }
        (None, Some(observer)) => {
            let record = record.clone();
            let observer_only: TextSink = Arc::new(move |delta: &str| {
                record(delta);
                observer(LoopEvent::Text {
                    delta: delta.to_string(),
                });
            });
            turn.client.stream(request, observer_only)
        }
        (None, None) => turn.client.create(request),
    };

    match turn.interrupt.as_ref() {
        Some(cancel) => tokio::select! {
            _ = cancel.wait() => None,
            response = fut => Some(response),
        },
        None => Some(fut.await),
    }
}

/// The stand-down result on interrupt: reply is text already streamed (or one explanatory line),
/// and `interrupted: true` lets the caller persist it honestly, not pass off half an answer.
/// The stand-down scene assembles the interruption result. Past
/// seven or eight params, a struct reads better, and adding a field no longer breaks four sites.
struct Scene {
    round_id: String,
    streamed: Arc<Mutex<String>>,
    tool_calls: Vec<ToolOutcome>,
    iterations: i32,
    usage: Usage,
    messages: Vec<Message>,
    guard: GuardReport,
    estimated_input_tokens: usize,
    observed_input_tokens: usize,
}

fn interrupted_result(scene: Scene) -> LoopResult {
    let Scene {
        round_id,
        streamed,
        tool_calls,
        iterations,
        usage,
        messages,
        guard,
        estimated_input_tokens,
        observed_input_tokens,
    } = scene;
    let partial = streamed
        .lock()
        .expect("the streamed lock should not be poisoned")
        .clone();
    let reply = if partial.trim().is_empty() {
        "(this turn was interrupted.)".to_string()
    } else {
        partial
    };
    LoopResult {
        stop_reason: StopReason::Other,
        token_budget_reached: false,
        stop_detail: None,
        round_id,
        reply,
        tool_calls,
        iterations,
        usage,
        messages,
        interrupted: true,
        guard,
        estimated_input_tokens,
        observed_input_tokens,
    }
}

/// An empty observer, saving callers a closure when they need no events.
#[cfg(test)]
#[path = "loop_tests.rs"]
mod loop_tests;
