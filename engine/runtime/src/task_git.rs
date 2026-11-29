//! Human-only Git checkpoints in a managed task worktree.
//!
//! The helpers never touch the human checkout, stage unspecified files, push, run hooks, or
//! rewrite history. Hosts keep task locks, protocol views and notifications around them.

use std::{
    path::{Component, Path},
    process::Command,
};

pub fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let empty_hooks = tempfile::tempdir().map_err(|e| e.to_string())?;
    let out = Command::new("git")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("--literal-pathspecs")
        .arg("-C")
        .arg(root)
        .arg("-c")
        .arg(format!("core.hooksPath={}", empty_hooks.path().display()))
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "user.name=Jeeves",
            "-c",
            "user.email=jeeves@localhost",
        ])
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout)
            .trim_end_matches(['\r', '\n'])
            .into())
    } else {
        Err("git refused the checkpoint operation; inspect the task worktree".into())
    }
}

fn check_path(root: &Path, value: &str, allow_future: bool) -> Result<bool, String> {
    let path = Path::new(value);
    if value.is_empty() || value.len() > 1024 || value.contains(['\r', '\n', '\0']) {
        return Err("invalid checkpoint path".into());
    }
    let mut current = root.to_path_buf();
    let mut metadata = None;
    for component in path.components() {
        let Component::Normal(part) = component else {
            return Err("checkpoint paths must be relative files".into());
        };
        if part.to_string_lossy().eq_ignore_ascii_case(".git") {
            return Err("Git metadata cannot be checkpointed".into());
        }
        current.push(part);
        metadata = match std::fs::symlink_metadata(&current) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err("symbolic links cannot be checkpointed".into());
            }
            Ok(m) => Some(m),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err("checkpoint path could not be checked".into()),
        };
    }
    match metadata {
        None => {
            let tracked = git(root, &["ls-files", "-z", "--", value])?;
            if tracked == format!("{value}\0") {
                return Ok(true);
            }
            if allow_future && tracked.is_empty() {
                return Ok(false);
            }
            return Err("a missing checkpoint path must name exactly one tracked file".into());
        }
        Some(m) if m.is_dir() => return Err("select explicit files, not directories".into()),
        Some(m) if !m.is_file() => return Err("checkpoint paths must be regular files".into()),
        Some(_) => {}
    }
    let filter = git(root, &["check-attr", "filter", "--", value])?;
    if !filter.ends_with(": filter: unspecified") && !filter.ends_with(": filter: unset") {
        return Err("files with external Git clean filters need a manual Git workflow".into());
    }
    Ok(true)
}

pub fn validate_root(root: &Path, branch: &str) -> Result<(), String> {
    if !root.join(".git").is_file()
        || root.canonicalize().map_err(|e| e.to_string())? != root
        || git(root, &["rev-parse", "--show-toplevel"])? != root.to_string_lossy()
        || git(root, &["branch", "--show-current"])? != branch
    {
        return Err("not the expected linked task worktree and branch".into());
    }
    let admin = std::path::PathBuf::from(git(root, &["rev-parse", "--absolute-git-dir"])?)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let managed = root
        .parent()
        .ok_or("task worktree has no parent directory")?;
    if admin.starts_with(managed) {
        return Err("Git administration must be outside the managed worktrees".into());
    }
    let backlink = std::fs::read_to_string(admin.join("gitdir")).map_err(|e| e.to_string())?;
    let backlink = admin.join(backlink.trim_end_matches(['\r', '\n']));
    if backlink != root.join(".git")
        && backlink.canonicalize().ok().as_deref() != Some(&root.join(".git"))
    {
        return Err("Git administration belongs to a different worktree".into());
    }
    Ok(())
}

fn selected_paths<'a>(
    root: &Path,
    paths: &'a [String],
    allow_future: bool,
) -> Result<Vec<&'a str>, String> {
    if paths.is_empty() || paths.len() > 32 {
        return Err("select between 1 and 32 explicit file paths".into());
    }
    let mut selected = Vec::new();
    for path in paths {
        if check_path(root, path, allow_future)? {
            selected.push(path.as_str());
        }
    }
    Ok(selected)
}

pub fn validate_paths(root: &Path, paths: &[String], allow_future: bool) -> Result<(), String> {
    selected_paths(root, paths, allow_future)?;
    Ok(())
}

pub fn commit(
    root: &Path,
    branch: &str,
    paths: &[String],
    automatic: bool,
) -> Result<String, String> {
    validate_root(root, branch)?;
    let selected = selected_paths(root, paths, automatic)?;
    if !git(root, &["diff", "--cached", "--name-only"])?.is_empty() {
        return Err("existing staged changes must be reviewed before making a checkpoint".into());
    }
    if selected.is_empty() {
        return git(root, &["rev-parse", "HEAD"]);
    }
    let mut add = vec!["add", "-A", "--"];
    add.extend(selected.iter().copied());
    git(root, &add)?;
    if git(root, &["diff", "--cached", "--name-only"])?.is_empty() {
        return git(root, &["rev-parse", "HEAD"]);
    }
    let mut args = vec!["commit", "--only", "-m", "Jeeves task checkpoint", "--"];
    args.extend(selected);
    git(root, &args)?;
    git(root, &["rev-parse", "HEAD"])
}
