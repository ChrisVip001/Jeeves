//! Long tasks: creation, operations, waits, git checkpoints, artifacts and review.
use super::*;
#[cfg(feature = "assistant")]
use jeeves_assistant::interaction;
use jeeves_engine_host::host::EventOutlet;
#[cfg(not(feature = "assistant"))]
use jeeves_engine_host::workbench::headless as interaction;

pub(super) async fn route(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    _request_id: &RequestId,
    sink: &dyn EventOutlet,
) -> Result<Option<Outcome>, ErrorObject> {
    match method {
        methods::TASK_OPERATIONS => {
            let p: TaskGetParams = parse(params, method)?;
            respond(
                jeeves_engine_host::workbench::task::operations::inspect(server, &p.task_id)
                    .await?,
            )
        }
        methods::TASK_RECONCILE => {
            let p: jeeves_protocol::TaskReconcileParams = parse(params, method)?;
            respond(
                jeeves_engine_host::workbench::task::operations::reconcile(server, sink, p).await?,
            )
        }
        methods::TASK_WAIT => {
            let p: jeeves_protocol::TaskWaitParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::task::inputs::declare(server, sink, p).await?)
        }
        methods::TASK_SIGNAL => {
            let p: jeeves_protocol::TaskSignalParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::task::inputs::signal(server, p).await?)
        }
        methods::TASK_WAKE => {
            let p: jeeves_protocol::TaskWakeParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::task::inputs::wake(server, p).await?)
        }
        methods::TASK_START => {
            let p: jeeves_protocol::TaskStartParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::task::start(server, sink, p).await?)
        }
        methods::TASK_CREATE => {
            let mut p: TaskCreateParams = parse(params, method)?;
            let main = interaction::require_main(p.session_id.as_deref())?;
            interaction::main_session(server, sink).await?;
            p.session_id = Some(main.into());
            respond(jeeves_engine_host::workbench::task::create(server, p).await?)
        }
        methods::TASK_LIST => {
            let p = match params.filter(|v| !v.is_null()) {
                Some(value) => parse(Some(value), method)?,
                None => jeeves_protocol::TaskListParams { cursor: None },
            };
            respond(jeeves_engine_host::workbench::task::list(server, p.cursor.as_deref()).await?)
        }
        methods::TASK_VIEW => {
            let p: SessionViewParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::task::view_of(server, &p.session_id).await?)
        }
        methods::TASK_EVENTS => {
            let p: jeeves_protocol::TaskEventsParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::task::events(server, p).await?)
        }
        methods::TASK_GET => {
            let p: TaskGetParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::task::get(server, &p.task_id).await?)
        }
        methods::TASK_INTEGRATE => respond(
            jeeves_engine_host::workbench::task::integration::integrate(
                server,
                parse(params, method)?,
            )
            .await?,
        ),
        methods::TASK_GIT_CHECKPOINT => {
            let p: jeeves_protocol::TaskGitCheckpointParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::task::git_checkpoint::create(server, p).await?)
        }
        methods::TASK_GIT_CHECKPOINT_POLICY => {
            let p: jeeves_protocol::TaskGetParams = parse(params, method)?;
            respond(
                jeeves_engine_host::workbench::task::git_checkpoint::policy(server, &p.task_id)
                    .await?,
            )
        }
        methods::TASK_GIT_CHECKPOINT_POLICY_SET => {
            let p: jeeves_protocol::TaskGitCheckpointPolicyParams = parse(params, method)?;
            respond(
                jeeves_engine_host::workbench::task::git_checkpoint::set_policy(server, p).await?,
            )
        }
        methods::TASK_RUNS => {
            let p: TaskGetParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::task::runs(server, &p.task_id).await?)
        }
        methods::TASK_REVIEW_CAPTURE => {
            let p: jeeves_protocol::TaskReviewCaptureParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::task::review::capture(server, p).await?)
        }
        methods::TASK_ARTIFACTS => {
            let p: jeeves_protocol::TaskArtifactsParams = parse(params, method)?;
            respond(
                jeeves_engine_host::workbench::task::artifacts(
                    server,
                    &p.task_id,
                    p.run_id.as_deref(),
                )
                .await?,
            )
        }
        methods::TASK_FILE => {
            let p: jeeves_protocol::TaskFileParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::task::files::read(server, p).await?)
        }
        methods::TASK_SUSPEND => {
            let p: TaskActionParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::task::suspend(server, sink, p).await?)
        }
        methods::TASK_RESUME => {
            let p: TaskActionParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::task::resume(server, sink, p).await?)
        }
        methods::TASK_GOAL_CONFIRM => {
            let p: jeeves_protocol::TaskGoalConfirmParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::task::confirm_goal(server, sink, p).await?)
        }
        methods::TASK_GOAL_SET => {
            let p: jeeves_protocol::TaskGoalSetParams = parse(params, method)?;
            let row = server
                .set_task_goal(&p.session_id, p.condition.as_deref())
                .await;
            respond(jeeves_protocol::TaskGoalSetResponse {
                task_id: row.as_ref().map(|r| r.id.clone()),
                goal_condition: row.as_ref().and_then(|r| r.goal_condition.clone()),
                max_rounds: row.map(|r| r.max_rounds),
            })
        }
        methods::TASK_CANCEL => {
            let p: TaskActionParams = parse(params, method)?;
            respond(jeeves_engine_host::workbench::task::cancel(server, sink, p).await?)
        }
        methods::TODO_VIEW => {
            let p: SessionViewParams = parse(params, method)?;
            respond(server.todo_view(&p.session_id))
        }
        _ => return Ok(None),
    }
    .map(Some)
}
