//! Drive an admitted execution until its first strategy boundary and through settlement.
use crate::turn_attachments::{attachment_digests, resolve_attachments};
use crate::turn_capability::required_line;
use crate::turn_driver::{DriveTask, drive_task};
use crate::turn_entry::TurnOutcome;
use crate::turn_execution::{TurnExecutionHost, full_turn, internal};
use crate::turn_finalize::finalize_turn;
use crate::turn_lifecycle::fail_turn;
use jeeves_protocol::{ErrorObject, ServerNotification, TurnAttachment, TurnStartedNotification};
use jeeves_provider::Resolved;
use jeeves_provider::meter;
use jeeves_runtime::turn_lifecycle::retry_outlet;
use jeeves_runtime::{
    task_host::notify,
    turn_context::{TurnFrame, interruptible, resolve_turn_cwd},
    turn_host::TurnHost,
};
use jeeves_state::TaskRow;
use jeeves_verification::verify::Acceptance;
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicI32, Ordering},
    },
};

#[derive(Serialize, Deserialize)]
enum Version {
    #[serde(rename = "1")]
    V1,
}

#[derive(Serialize, Deserialize)]
pub struct StartInput {
    version: Version,
    pub cwd: Option<String>,
    tier: Option<String>,
    attachments: Option<Vec<TurnAttachment>>,
    digests: Option<Vec<String>>,
}

impl StartInput {
    pub fn new(
        cwd: Option<&Path>,
        tier: Option<String>,
        attachments: Option<Vec<TurnAttachment>>,
    ) -> Self {
        Self {
            version: Version::V1,
            cwd: cwd.map(|path| path.display().to_string()),
            tier,
            attachments,
            digests: None,
        }
    }

    pub async fn pin_attachments(&mut self, home: &Path) -> Result<(), ErrorObject> {
        if let Some(items) = self
            .attachments
            .as_deref()
            .filter(|items| !items.is_empty())
        {
            self.digests = Some(attachment_digests(home.to_path_buf(), items).await?);
        }
        Ok(())
    }
}

pub struct InitialExecution<'a, H: TurnExecutionHost> {
    pub(crate) assignment: &'a str,
    pub(crate) input: StartInput,
    pub(crate) task: Option<TaskRow>,
    pub(crate) acceptance: Vec<Acceptance>,
    pub(crate) run_id: Option<String>,
    pub(crate) frame: TurnFrame<'a>,
    pub(crate) recovered: bool,
    pub(crate) started: std::time::Instant,
    marker: std::marker::PhantomData<&'a H>,
}

impl<'a, H: TurnExecutionHost> InitialExecution<'a, H> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        assignment: &'a str,
        input: StartInput,
        task: Option<TaskRow>,
        acceptance: Vec<Acceptance>,
        run_id: Option<String>,
        frame: TurnFrame<'a>,
        recovered: bool,
        started: std::time::Instant,
    ) -> Self {
        Self {
            assignment,
            input,
            task,
            acceptance,
            run_id,
            frame,
            recovered,
            started,
            marker: std::marker::PhantomData,
        }
    }

    pub async fn execute(self, host: &H, resolved: Resolved) -> Result<TurnOutcome, ErrorObject> {
        let Self {
            assignment,
            input,
            task,
            acceptance,
            run_id,
            frame,
            started,
            recovered,
            ..
        } = self;
        let session_id = frame.session_id;
        let turn_id = frame.turn_id;
        let sink = frame.sink;
        let saved = host
            .binding_load(run_id.as_deref())
            .await
            .map_err(internal)?;
        let (resolved, turn_route, profile) = if let Some(saved) = saved.as_ref() {
            (
                host.binding_resolve(saved, &resolved).map_err(internal)?,
                None,
                None,
            )
        } else {
            let classifier = meter::metered(
                host.pool(),
                &resolved,
                session_id,
                turn_id,
                run_id.as_deref(),
                "routing",
            );
            let route = host.resolved_for_turn(
                resolved.clone(),
                &classifier,
                assignment,
                input.tier.as_deref(),
            );
            let (resolved, turn_route, tier_profile) =
                interruptible(frame.interrupt.as_ref(), "model routing", route)
                    .await
                    .unwrap_or((resolved, None, None));

            let line = required_line(input.attachments.as_deref());
            let (resolved, line_route, line_profile) = host.resolved_for_line(resolved, line);
            let active = host.active_profile();
            (
                resolved,
                line_route.or(turn_route),
                line_profile.or(tier_profile).or(active),
            )
        };

        let user_images = match resolve_attachments(
            host.home(),
            input.attachments,
            &resolved.provider_id,
            resolved.vision,
            input.digests,
        )
        .await
        {
            Ok(images) => images,
            Err(error) => {
                if let Some(task) = &task {
                    host.checkpoints()
                        .review(turn_id, run_id.as_deref(), &error.message)
                        .await
                        .map_err(internal)?;
                    if let Some(current) = host.tasks().get(&task.id).await.map_err(internal)? {
                        notify(sink, &current, Some(&error.message));
                    }
                }
                return Err(error);
            }
        };

        if let Some(id) = run_id.as_deref()
            && saved.is_none()
        {
            host.binding_pin(id, &resolved, profile)
                .await
                .map_err(internal)?;
        }

        let planner = meter::metered(
            host.pool(),
            &resolved,
            session_id,
            turn_id,
            run_id.as_deref(),
            "planning",
        );
        let plan = interruptible(
            frame.interrupt.as_ref(),
            "task planning",
            jeeves_harness::planning::load_plan(
                &host.steps(),
                host.settings().plan_enabled,
                &planner,
                task.as_ref(),
                &acceptance,
            ),
        )
        .await
        .flatten();
        let round_no = 1;
        let max_rounds = task
            .as_ref()
            .map(|row| row.max_rounds.max(1))
            .unwrap_or_else(|| host.settings().goal_max_rounds.max(1));
        if let Some(path) = &frame.turn_cwd {
            host.record_workspace(path);
        }

        host.receipt_started(
            sink,
            TurnStartedNotification {
                turn_id: turn_id.to_owned(),
                session_id: session_id.to_owned(),
                user_message: assignment.to_owned(),
                ts: chrono::Local::now().to_rfc3339(),
            },
        )
        .await?;

        if recovered {
            sink.notification(ServerNotification::TurnResumed(
                jeeves_protocol::TurnResumedNotification {
                    turn_id: turn_id.to_owned(),
                    session_id: session_id.to_owned(),
                    from_iterations: 0,
                    reason: "reconcile: admitted task before the first strategy checkpoint".into(),
                },
            ));
        }
        let mut message = jeeves_harness::planning::with_plan(assignment.to_owned(), plan.as_ref());
        if !recovered {
            let hooks = host.hooks();
            match jeeves_hooks::user_prompt_submit(
                hooks.as_deref(),
                session_id,
                frame.turn_cwd.as_deref(),
                assignment,
            )
            .await
            {
                jeeves_hooks::PromptVerdict::Blocked(reason) => {
                    let message = format!("A lifecycle hook blocked this message: {reason}");
                    eprintln!("(jeeves) {message}");
                    fail_turn(
                        host,
                        sink,
                        turn_id,
                        run_id.as_deref(),
                        task.as_ref().map(|task| task.id.as_str()),
                        &message,
                    )
                    .await;
                    return Err(ErrorObject {
                        code: jeeves_protocol::codes::INVALID_REQUEST,
                        message,
                        data: None,
                    });
                }
                jeeves_hooks::PromptVerdict::Proceed { context } => {
                    message = jeeves_hooks::with_context(&message, context.as_deref());
                }
            }
        }

        let retries = Arc::new(AtomicI32::new(0));
        let retry_sink = retry_outlet(sink, turn_id, retries.clone());

        let dispatched: Result<_, ErrorObject> =
            jeeves_provider::retry::with_note_sink(retry_sink, async {
                full_turn(
                    host,
                    &resolved,
                    &message,
                    Some(assignment),
                    user_images,
                    frame.clone(),
                    None,
                )
                .await
            })
            .await;

        let full = match dispatched {
            Ok(full) => full,
            Err(error) => {
                fail_turn(
                    host,
                    sink,
                    turn_id,
                    run_id.as_deref(),
                    task.as_ref().map(|task| task.id.as_str()),
                    &error.message,
                )
                .await;
                return Err(error);
            }
        };

        let jeeves_harness::driver::DrivenTask {
            full,
            decision,
            goal_status,
            round_no,
        } = drive_task(
            DriveTask {
                host,
                resolved: &resolved,
                task,
                assignment,
                run_id: run_id.clone(),
                frame,
                plan,
                round_no,
                max_rounds,
                started,
                wall_offset_ms: 0,
            },
            full,
        )
        .await?;

        let crate::turn_execution::FullTurn {
            result, history, ..
        } = full;

        finalize_turn(
            host,
            sink,
            jeeves_runtime::turn_state::FinishedTurn {
                recovered,
                session_id: session_id.to_owned(),
                turn_id: turn_id.to_owned(),
                user_message: assignment,
                resolved: &resolved,
                result,
                route_reason: turn_route,
                retries: retries.load(Ordering::Relaxed),
                goal_status,
                goal_rounds: round_no,
                history,
                started,
                run_id,
                decision: Some(decision),
            },
        )
        .await
    }
}

pub async fn restore<H: TurnHost>(
    host: &H,
    row: &jeeves_state::CheckpointRow,
    encoded: &str,
    amendments: &[jeeves_provider::Message],
    worktree: Option<&Path>,
) -> anyhow::Result<(StartInput, Option<std::path::PathBuf>)> {
    use anyhow::{Context, ensure};
    let input: StartInput =
        serde_json::from_str(encoded).context("Unsupported or damaged admission checkpoint")?;
    ensure!(
        row.run_id.is_some()
            && row.round_id.is_none()
            && row.iterations == 0
            && amendments
                .iter()
                .all(|message| message.role == jeeves_provider::Role::User
                    && message
                        .content
                        .iter()
                        .all(|block| matches!(block, jeeves_provider::ContentBlock::Text { .. }))),
        "Admission checkpoint contains strategy work; review its evidence"
    );
    let (operations, unknown) = jeeves_state::checkpoints::admission_state(
        host.pool(),
        &row.turn_id,
        row.run_id.as_deref(),
    )
    .await?;
    ensure!(
        !operations,
        "An admitted task already has recorded operations; reconcile them before continuing"
    );
    ensure!(
        !unknown,
        "A preparatory model request was interrupted with unknown usage; explicitly resume to authorize another attempt"
    );
    if let Some(items) = input
        .attachments
        .as_deref()
        .filter(|items| !items.is_empty())
    {
        let current = attachment_digests(host.home(), items)
            .await
            .map_err(|error| anyhow::anyhow!(error.message))?;
        ensure!(
            Some(&current) == input.digests.as_ref(),
            "Staged attachments changed since admission; review the input before continuing"
        );
    }
    let cwd = resolve_turn_cwd(&input.cwd).map_err(|error| anyhow::anyhow!(error.message))?;
    if let Some(root) = worktree {
        jeeves_tools::roots::check_worktree(root, cwd.as_deref().unwrap_or(root))
            .map_err(anyhow::Error::msg)?;
    }
    Ok((input, cwd))
}
