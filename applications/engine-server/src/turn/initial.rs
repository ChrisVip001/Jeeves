//! Drive an admitted execution until its first strategy boundary and through settlement.
use super::{
    FinishedTurn, FullTurn, TurnFrame, driver, fail_turn, finalize_turn, full_turn, load_plan,
    resolve_attachments, retry_outlet,
};
use crate::Server;
use chrono::Local;
use jeeves_protocol::{ErrorObject, ServerNotification, TurnAttachment, TurnStartedNotification};
use jeeves_provider::Resolved;
use jeeves_state::TaskRow;
use jeeves_verification::verify::Acceptance;
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicI32, Ordering},
};

#[derive(Serialize, Deserialize)]
enum Version {
    #[serde(rename = "1")]
    V1,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct StartInput {
    version: Version,
    pub(crate) cwd: Option<String>,
    tier: Option<String>,
    attachments: Option<Vec<TurnAttachment>>,
    digests: Option<Vec<String>>,
}

impl StartInput {
    pub(crate) fn new(
        cwd: Option<&std::path::Path>,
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
    pub(super) async fn pin_attachments(&mut self, server: &Server) -> Result<(), ErrorObject> {
        if let Some(items) = self
            .attachments
            .as_deref()
            .filter(|items| !items.is_empty())
        {
            self.digests =
                Some(super::attachments::attachment_digests(server.settings().home, items).await?);
        }
        Ok(())
    }
}

pub(crate) struct InitialExecution<'a> {
    pub(crate) assignment: &'a str,
    pub(crate) input: StartInput,
    pub(crate) task: Option<TaskRow>,
    pub(crate) acceptance: Vec<Acceptance>,
    pub(crate) run_id: Option<String>,
    pub(crate) frame: TurnFrame<'a>,
    pub(crate) recovered: bool,
    pub(crate) started: std::time::Instant,
}

impl InitialExecution<'_> {
    pub(crate) async fn execute(
        self,
        server: &Server,
        resolved: Resolved,
    ) -> Result<super::TurnOutcome, ErrorObject> {
        let Self {
            assignment,
            input,
            task,
            acceptance,
            run_id,
            frame,
            started,
            recovered,
        } = self;
        let session_id = frame.session_id;
        let turn_id = frame.turn_id;
        let sink = frame.sink;
        let saved = crate::run_route::load(server, run_id.as_deref())
            .await
            .map_err(crate::rpc_error::internal)?;
        let (resolved, turn_route, profile) = if let Some(saved) = saved.as_ref() {
            (
                saved
                    .resolve(server, &resolved)
                    .map_err(crate::rpc_error::internal)?,
                None,
                None,
            )
        } else {
            let active = server
                .host
                .models
                .read()
                .expect("models lock")
                .active
                .clone();
            let classifier = super::meter::metered(
                &server.engine.pool,
                &resolved,
                session_id,
                turn_id,
                run_id.as_deref(),
                "routing",
            );
            let route = server.resolved_for_turn(
                resolved.clone(),
                &classifier,
                assignment,
                input.tier.as_deref(),
            );
            let (resolved, turn_route, tier_profile) =
                super::interruptible(frame.interrupt.as_ref(), "model routing", route)
                    .await
                    .unwrap_or((resolved, None, None));

            let line = super::capability::required_line(input.attachments.as_deref());
            let (resolved, line_route, line_profile) = server.resolved_for_line(resolved, line);
            (
                resolved,
                line_route.or(turn_route),
                line_profile.or(tier_profile).or(active),
            )
        };

        let user_images = match resolve_attachments(
            server,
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
                    server
                        .engine
                        .checkpoints
                        .review(turn_id, run_id.as_deref(), &error.message)
                        .await
                        .map_err(crate::rpc_error::internal)?;
                    if let Some(current) = server
                        .engine
                        .tasks
                        .get(&task.id)
                        .await
                        .map_err(crate::rpc_error::internal)?
                    {
                        crate::task::notify(sink, &current, Some(&error.message));
                    }
                }
                return Err(error);
            }
        };

        if let Some(id) = run_id.as_deref()
            && saved.is_none()
        {
            crate::run_route::pin(server, id, &resolved, profile)
                .await
                .map_err(crate::rpc_error::internal)?;
        }

        let planner = super::meter::metered(
            &server.engine.pool,
            &resolved,
            session_id,
            turn_id,
            run_id.as_deref(),
            "planning",
        );
        let plan = super::interruptible(
            frame.interrupt.as_ref(),
            "task planning",
            load_plan(
                &server.engine.steps,
                server.settings().plan_enabled,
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
            .unwrap_or_else(|| {
                server
                    .host
                    .settings
                    .read()
                    .expect("the settings lock cannot be poisoned")
                    .goal_max_rounds
                    .max(1)
            });
        if let Some(path) = &frame.turn_cwd {
            jeeves_config::workspaces::record_workspace(
                &server.settings().home,
                &path.display().to_string(),
            );
        }

        crate::interaction::receipt::started(
            server,
            sink,
            TurnStartedNotification {
                turn_id: turn_id.to_owned(),
                session_id: session_id.to_owned(),
                user_message: assignment.to_owned(),
                ts: Local::now().to_rfc3339(),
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
        let message = jeeves_harness::planning::with_plan(assignment.to_owned(), plan.as_ref());

        let retries = Arc::new(AtomicI32::new(0));
        let retry_sink = retry_outlet(sink, turn_id, retries.clone());

        let dispatched: Result<_, jeeves_protocol::ErrorObject> =
            jeeves_provider::retry::with_note_sink(retry_sink, async {
                full_turn(
                    server,
                    &resolved,
                    &message,
                    user_images,
                    frame.clone(),
                    None,
                )
                .await
            })
            .await;

        let full = match dispatched {
            Ok(full) => full,
            Err(e) => {
                fail_turn(
                    server,
                    sink,
                    turn_id,
                    run_id.as_deref(),
                    task.as_ref().map(|task| task.id.as_str()),
                    &e.message,
                )
                .await;
                return Err(e);
            }
        };

        let driver::DrivenTask {
            full,
            decision,
            goal_status,
            round_no,
        } = driver::drive_task(
            driver::DriveTask {
                server,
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

        let FullTurn {
            result, history, ..
        } = full;

        finalize_turn(
            server,
            sink,
            FinishedTurn {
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

/// Only owner amendments can precede the first strategy boundary. An interrupted
/// preparatory model request has an unknown cost until a person authorizes another attempt.
pub(crate) async fn restore(
    server: &Server,
    row: &jeeves_state::CheckpointRow,
    encoded: &str,
    amendments: &[jeeves_provider::Message],
    worktree: Option<&std::path::Path>,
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
    let (operations, unknown): (bool,bool) = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM tool_operations WHERE turn_id=?),
                EXISTS(SELECT 1 FROM model_requests WHERE run_id=? AND (termination='in_flight' OR (termination='interrupted' AND retry_authorized_at IS NULL)))"
    ).bind(&row.turn_id).bind(&row.run_id).fetch_one(&server.engine.pool).await?;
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
        let current = super::attachments::attachment_digests(server.settings().home, items)
            .await
            .map_err(|err| anyhow::anyhow!(err.message))?;
        ensure!(
            Some(&current) == input.digests.as_ref(),
            "Staged attachments changed since admission; review the input before continuing"
        );
    }
    let cwd =
        super::resolve_turn_cwd(&input.cwd).map_err(|error| anyhow::anyhow!(error.message))?;
    if let Some(root) = worktree {
        jeeves_tools::roots::check_worktree(root, cwd.as_deref().unwrap_or(root))
            .map_err(anyhow::Error::msg)?;
    }
    Ok((input, cwd))
}
