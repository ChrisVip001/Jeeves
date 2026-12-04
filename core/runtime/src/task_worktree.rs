//! Identify the isolation boundary pinned to a task.
use std::path::{Path, PathBuf};
pub fn branch_of(task_id: &str) -> String {
    format!("jeeves/{task_id}")
}

/// Recover the original boundary from the persisted task, independent of a turn's requested cwd.
pub fn owned(home: &Path, task: Option<&jeeves_state::TaskRow>) -> Option<PathBuf> {
    let task = task?;
    managed_path(home, &task.id, task.cwd.as_deref()).map(Path::to_path_buf)
}

fn managed_path<'a>(home: &Path, id: &str, cwd: Option<&'a str>) -> Option<&'a Path> {
    let path = Path::new(cwd?);
    if path.file_name()? != id {
        return None;
    }
    let worktrees = home
        .canonicalize()
        .unwrap_or_else(|_| home.to_owned())
        .join("worktrees");
    let parent = path.parent()?;
    (parent == worktrees || worktrees.canonicalize().ok().as_deref() == Some(parent))
        .then_some(path)
}

/// The worktree and branch behind a task's `cwd`, when it is one of ours.
pub fn of(home: &Path, task_id: &str, cwd: Option<&str>) -> Option<(String, String)> {
    let path = managed_path(home, task_id, cwd)?;
    Some((path.display().to_string(), branch_of(task_id)))
}
