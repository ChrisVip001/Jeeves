//! Human-only checkpoint RPCs. The Git mechanics live in `jeeves-runtime`; the host owns the task
//! lock, protocol views and event publication.

use jeeves_protocol::{
    ErrorObject, TaskGitCheckpointParams, TaskGitCheckpointPolicyParams,
    TaskGitCheckpointPolicyResponse, TaskGitCheckpointResponse, codes,
};
use jeeves_runtime::task_git::{commit, validate_paths};
use jeeves_runtime::task_host::TaskHost;
use std::path::Path;

fn rejected(message: impl ToString) -> ErrorObject {
    ErrorObject {
        code: codes::INVALID_PARAMS,
        message: message.to_string(),
        data: None,
    }
}

pub async fn create<H: TaskHost>(
    host: &H,
    p: TaskGitCheckpointParams,
) -> Result<TaskGitCheckpointResponse, ErrorObject> {
    if !p.confirmed {
        return Err(rejected("explicit human confirmation is required"));
    }
    let lock = host.session_write_lock(&format!("task-control:{}", p.task_id));
    let _guard = lock.lock().await;
    let task = host
        .tasks()
        .get(&p.task_id)
        .await
        .map_err(rejected)?
        .ok_or_else(|| rejected("task does not exist"))?;
    if task.status == jeeves_state::TaskStatus::Running || task.current_turn_id.is_some() {
        return Err(rejected(
            "pause or finish the task before creating a Git checkpoint",
        ));
    }
    let (root, branch) =
        jeeves_runtime::task_worktree::of(&host.home(), &task.id, task.cwd.as_deref())
            .ok_or_else(|| rejected("only a Jeeves linked task worktree can be checkpointed"))?;
    let branch_for_commit = branch.clone();
    let hash = tokio::task::spawn_blocking(move || {
        commit(Path::new(&root), &branch_for_commit, &p.paths, false)
    })
    .await
    .map_err(rejected)?
    .map_err(rejected)?;
    host.events().append(&task.id,None,"git_checkpoint",Some(&hash)).await.map_err(|_|rejected(format!("commit {hash} exists but its task event could not be recorded; inspect the worktree")))?;
    eprintln!("(jeeves) task {}: local Git checkpoint {hash}", task.id);
    Ok(TaskGitCheckpointResponse {
        task_id: task.id,
        commit: hash,
        branch,
    })
}

pub async fn policy<H: TaskHost>(
    host: &H,
    task_id: &str,
) -> Result<TaskGitCheckpointPolicyResponse, ErrorObject> {
    let paths = jeeves_state::git_checkpoints::policy(host.pool(), task_id)
        .await
        .map_err(rejected)?;
    Ok(TaskGitCheckpointPolicyResponse {
        task_id: task_id.into(),
        enabled: paths.is_some(),
        paths: paths.unwrap_or_default(),
    })
}

pub async fn set_policy<H: TaskHost>(
    host: &H,
    p: TaskGitCheckpointPolicyParams,
) -> Result<TaskGitCheckpointPolicyResponse, ErrorObject> {
    if !p.confirmed {
        return Err(rejected("explicit human confirmation required"));
    }
    let lock = host.session_write_lock(&format!("task-control:{}", p.task_id));
    let _guard = lock.lock().await;
    let task = host
        .tasks()
        .get(&p.task_id)
        .await
        .map_err(rejected)?
        .ok_or_else(|| rejected("task does not exist"))?;
    if task.status == jeeves_state::TaskStatus::Running || task.current_turn_id.is_some() {
        return Err(rejected(
            "stop the task before changing the checkpoint policy",
        ));
    }
    let (root, _branch) =
        jeeves_runtime::task_worktree::of(&host.home(), &task.id, task.cwd.as_deref()).ok_or_else(
            || rejected("only an isolated task worktree supports automatic checkpoints"),
        )?;
    if p.enabled {
        let paths = p.paths.clone();
        tokio::task::spawn_blocking(move || {
            validate_paths(Path::new(&root), &paths, true)?;
            Ok::<(), String>(())
        })
        .await
        .map_err(rejected)?
        .map_err(rejected)?;
    }
    jeeves_state::git_checkpoints::set_policy(
        host.pool(),
        &task.id,
        p.enabled.then_some(p.paths.as_slice()),
    )
    .await
    .map_err(rejected)?;
    eprintln!(
        "(jeeves) task {}: automatic Git checkpoints {}",
        task.id,
        if p.enabled {
            "enabled for human-selected paths"
        } else {
            "disabled"
        }
    );
    policy(host, &task.id).await
}

/// Called after the state checkpoint commits, before the next model call. A failed Git
/// checkpoint stops execution rather than claiming a snapshot we cannot identify.
pub async fn record_boundary<H: TaskHost>(
    host: &H,
    turn_id: &str,
    run_id: &str,
    digest: &str,
) -> Result<(), String> {
    let Some(run) = host.runs().get(run_id).await.map_err(|e| e.to_string())? else {
        return Err("task execution missing at checkpoint".into());
    };
    if jeeves_state::git_checkpoints::policy(host.pool(), &run.task_id)
        .await
        .map_err(|e| e.to_string())?
        .is_none()
    {
        return Ok(());
    }
    let lock = host.session_write_lock(&format!("task-control:{}", run.task_id));
    let _guard = lock.lock().await;
    let Some(paths) = jeeves_state::git_checkpoints::policy(host.pool(), &run.task_id)
        .await
        .map_err(|e| e.to_string())?
    else {
        return Ok(());
    };
    let task = host
        .tasks()
        .get(&run.task_id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("checkpoint task missing")?;
    if task.status != jeeves_state::TaskStatus::Running
        || task.current_turn_id.as_deref() != Some(turn_id)
    {
        return Ok(());
    }
    if jeeves_state::git_checkpoints::boundary(host.pool(), &task.id, turn_id, digest)
        .await
        .map_err(|e| e.to_string())?
        .is_some()
    {
        return Ok(());
    }
    let (root, branch) =
        jeeves_runtime::task_worktree::of(&host.home(), &task.id, task.cwd.as_deref())
            .ok_or("checkpoint worktree identity changed")?;
    let sha = tokio::task::spawn_blocking(move || commit(Path::new(&root), &branch, &paths, true))
        .await
        .map_err(|e| e.to_string())??;
    if jeeves_state::git_checkpoints::record(host.pool(), &task.id, turn_id, digest, &sha)
        .await
        .map_err(|e| e.to_string())?
    {
        host.events()
            .append(&task.id, Some(run_id), "git_checkpoint", Some(&sha))
            .await
            .map_err(|e| e.to_string())?;
        eprintln!("(jeeves) task {}: automatic Git checkpoint {sha}", task.id);
    }
    Ok(())
}
