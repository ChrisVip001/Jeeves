//! A person links durable coding tasks and admits a specific child checkpoint.
//! Git changes only the pending parent's worktree. The parent still runs its own final checks.
use crate::task_git::{git, validate_root};
use crate::task_host::{TaskHost, internal, invalid};
use crate::task_worktree as worktree;
use jeeves_protocol::{ErrorObject, TaskGitCheckpointResponse, TaskIntegrateParams};
use jeeves_state::{TaskRow, TaskStatus};
use jeeves_verification::verify::{Acceptance, parse_checked};
use std::path::Path;

async fn reload<H: TaskHost>(host: &H, id: &str) -> Result<TaskRow, ErrorObject> {
    host.tasks()
        .get(id)
        .await
        .map_err(internal)?
        .ok_or_else(|| invalid("no such task"))
}

pub async fn parent_root<H: TaskHost>(host: &H, id: &str) -> Result<String, ErrorObject> {
    let task = reload(host, id).await?;
    let queued = jeeves_state::dispatch::TaskDispatch::new(host.pool().clone())
        .get(id)
        .await
        .map_err(internal)?
        .is_some();
    if task.status != TaskStatus::Pending || task.current_turn_id.is_some() || queued {
        return Err(invalid("the parent must be pending and not yet queued"));
    }
    if !parse_checked(&task.acceptance_json)
        .map_err(invalid)?
        .iter()
        .any(|check| matches!(check, Acceptance::CommandSucceeds { .. }))
    {
        return Err(invalid(
            "declare a final command check before attaching coding children",
        ));
    }
    let (root, branch) = worktree::of(&host.home(), id, task.cwd.as_deref())
        .ok_or_else(|| invalid("a coding parent needs a managed worktree"))?;
    let path = root.clone();
    tokio::task::spawn_blocking(move || validate_root(Path::new(&path), &branch))
        .await
        .map_err(internal)?
        .map_err(invalid)?;
    Ok(root)
}

pub async fn require_integrated<H: TaskHost>(host: &H, id: &str) -> Result<(), ErrorObject> {
    let next = jeeves_state::tasks::unintegrated_child(host.pool(), id)
        .await
        .map_err(internal)?;
    if let Some(child) = next {
        return Err(invalid(format!(
            "child {child} still needs integration before parent verification"
        )));
    }
    Ok(())
}

fn merge(
    parent: &Path,
    child: &Path,
    child_branch: &str,
    expected: &str,
) -> Result<String, String> {
    validate_root(child, child_branch)?;
    if git(child, &["rev-parse", "HEAD"])? != expected {
        return Err("the reviewed commit no longer matches the child head".into());
    }
    let base = git(parent, &["merge-base", "HEAD", expected])?;
    if base == expected {
        return git(parent, &["rev-parse", "HEAD"]);
    }
    if !git(parent, &["status", "--porcelain", "--untracked-files=no"])?.is_empty() {
        return Err("review the parent's staged or modified files before integration".into());
    }
    git(parent, &["merge-tree", "--write-tree", "HEAD", expected])
        .map_err(|_| "Git could not merge the child cleanly; resolve it in the parent worktree and confirm again".to_owned())?;
    git(
        parent,
        &[
            "merge",
            "--no-edit",
            "--no-overwrite-ignore",
            "--no-gpg-sign",
            expected,
        ],
    )?;
    git(parent, &["rev-parse", "HEAD"])
}

pub async fn integrate<H: TaskHost>(
    host: &H,
    p: TaskIntegrateParams,
) -> Result<TaskGitCheckpointResponse, ErrorObject> {
    if !p.confirmed || p.parent_task_id == p.child_task_id {
        return Err(invalid("confirm the exact commit of a distinct child task"));
    }
    let mut ids = [&p.parent_task_id, &p.child_task_id];
    ids.sort();
    let first = host.session_write_lock(&format!("task-control:{}", ids[0]));
    let second = host.session_write_lock(&format!("task-control:{}", ids[1]));
    let (_first, _second) = (first.lock().await, second.lock().await);
    let child = reload(host, &p.child_task_id).await?;
    if child.parent_task_id.as_deref() != Some(&p.parent_task_id)
        || child.status != TaskStatus::Done
    {
        return Err(invalid(
            "integration requires a completed child belonging to this parent",
        ));
    }
    let root = parent_root(host, &p.parent_task_id).await?;
    let (child_root, branch) = worktree::of(&host.home(), &child.id, child.cwd.as_deref())
        .ok_or_else(|| invalid("child worktree unavailable"))?;
    let expected = p.commit.clone();
    let merged = tokio::task::spawn_blocking(move || {
        merge(Path::new(&root), Path::new(&child_root), &branch, &expected)
    })
    .await
    .map_err(internal)?
    .map_err(invalid)?;
    let mut tx = host.pool().begin().await.map_err(internal)?;
    let changed = jeeves_state::tasks::record_integration(&mut tx, &child.id, &p.commit)
        .await
        .map_err(internal)?;
    if changed {
        let detail =
            serde_json::json!({"childId":child.id,"childCommit":p.commit,"parentCommit":merged})
                .to_string();
        jeeves_state::events::append_child_integrated(&mut tx, &p.parent_task_id, &detail)
            .await
            .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(TaskGitCheckpointResponse {
        branch: worktree::branch_of(&p.parent_task_id),
        task_id: p.parent_task_id,
        commit: merged,
    })
}
