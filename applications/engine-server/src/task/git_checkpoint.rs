//! Human-only checkpoint RPCs; the Git mechanics and task guards live in `jeeves-runtime`.
use crate::Server;
use jeeves_protocol::{
    ErrorObject, TaskGitCheckpointParams, TaskGitCheckpointPolicyParams,
    TaskGitCheckpointPolicyResponse, TaskGitCheckpointResponse,
};

pub(crate) async fn create(
    server: &Server,
    p: TaskGitCheckpointParams,
) -> Result<TaskGitCheckpointResponse, ErrorObject> {
    jeeves_runtime::task_git_checkpoint::create(server, p).await
}

pub(crate) async fn policy(
    server: &Server,
    task_id: &str,
) -> Result<TaskGitCheckpointPolicyResponse, ErrorObject> {
    jeeves_runtime::task_git_checkpoint::policy(server, task_id).await
}

pub(crate) async fn set_policy(
    server: &Server,
    p: TaskGitCheckpointPolicyParams,
) -> Result<TaskGitCheckpointPolicyResponse, ErrorObject> {
    jeeves_runtime::task_git_checkpoint::set_policy(server, p).await
}

pub(crate) async fn record_boundary(
    server: &Server,
    turn_id: &str,
    run_id: &str,
    digest: &str,
) -> Result<(), String> {
    jeeves_runtime::task_git_checkpoint::record_boundary(server, turn_id, run_id, digest).await
}
