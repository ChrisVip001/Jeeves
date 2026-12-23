use super::*;

fn valid_branch_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name.len() <= 200
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-' | '/' | '@'))
}

fn valid_git_paths(body: &Value) -> Result<Vec<String>, String> {
    let paths: Vec<String> = body["paths"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    if paths.is_empty() {
        return Err("Select at least one file.".to_owned());
    }
    for path in &paths {
        if path.is_empty()
            || path.starts_with('/')
            || path.contains('\0')
            || path.split('/').any(|part| part == "..")
        {
            return Err("Invalid repository path.".to_owned());
        }
    }
    Ok(paths)
}

fn git_quiet(cwd: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(["-c", "core.fsmonitor=false", "-c", "core.quotePath=false"])
        .args(args)
        .current_dir(cwd)
        .output()
        .ok()?;
    if output.status.success() {
        Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        None
    }
}

fn github_web_url(remote: &str) -> Option<String> {
    let trimmed = remote.trim().trim_end_matches(".git").trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("https://github.com/") {
        let parts: Vec<&str> = rest.split('/').filter(|part| !part.is_empty()).collect();
        if parts.len() >= 2 {
            return Some(format!("https://github.com/{}/{}", parts[0], parts[1]));
        }
    }
    if let Some(rest) = trimmed.strip_prefix("git@github.com:") {
        let parts: Vec<&str> = rest.split('/').filter(|part| !part.is_empty()).collect();
        if parts.len() >= 2 {
            return Some(format!("https://github.com/{}/{}", parts[0], parts[1]));
        }
    }
    None
}

fn git_worktree_main(cwd: &Path) -> Option<PathBuf> {
    let output = git_quiet(cwd, &["worktree", "list", "--porcelain"])?;
    output
        .lines()
        .find_map(|line| line.strip_prefix("worktree ").map(PathBuf::from))
}

fn git_default_branch(cwd: &Path) -> Option<String> {
    if let Some(head) = git_quiet(
        cwd,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    ) {
        let short = head.rsplit('/').next().unwrap_or(&head).to_owned();
        if !short.is_empty() {
            return Some(short);
        }
    }
    let branches = git_quiet(
        cwd,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    )?;
    for name in ["main", "master", "trunk"] {
        if branches.lines().any(|branch| branch == name) {
            return Some(name.to_owned());
        }
    }
    branches.lines().next().map(str::to_owned)
}

pub(super) fn git_root_for(cwd: &Path) -> Result<PathBuf, String> {
    let root = git_quiet(cwd, &["rev-parse", "--show-toplevel"])
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "This folder is not a Git repository.".to_owned())?;
    Ok(PathBuf::from(root))
}

fn git_filter_names(root: &Path) -> Vec<String> {
    use std::collections::BTreeSet;
    let raw = git_quiet(
        root,
        &[
            "config",
            "--get-regexp",
            r"^filter\..*\.(clean|smudge|process)$",
        ],
    )
    .unwrap_or_default();
    let mut names = BTreeSet::new();
    for line in raw.lines() {
        let Some(key) = line.split_whitespace().next() else {
            continue;
        };
        let Some(rest) = key.strip_prefix("filter.") else {
            continue;
        };
        let Some((name, _)) = rest.rsplit_once('.') else {
            continue;
        };
        if !name.is_empty() {
            names.insert(name.to_owned());
        }
    }
    names.into_iter().collect()
}

fn git_filtered_paths(
    root: &Path,
    names: &[String],
    paths: &[String],
) -> std::collections::HashSet<String> {
    let mut filtered = std::collections::HashSet::new();
    if names.is_empty() {
        return filtered;
    }
    for chunk in paths.chunks(200) {
        let mut args = vec!["check-attr", "-z", "filter", "--"];
        args.extend(chunk.iter().map(String::as_str));
        let Some(output) = git_quiet(root, &args) else {
            continue;
        };
        let fields: Vec<&str> = output.split('\0').collect();
        for triple in fields.chunks(3) {
            if triple.len() == 3 && names.iter().any(|name| name == triple[2]) {
                filtered.insert(triple[0].to_owned());
            }
        }
    }
    filtered
}

fn valid_remote_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.contains("..")
        && name
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '/' | '-'))
}

fn validate_git_branch(root: &Path, name: &str) -> Result<(), String> {
    if name.is_empty() || name.starts_with('-') || name.len() > 200 {
        return Err("Invalid branch name.".to_owned());
    }
    git_command(root, &["check-ref-format", "--branch", name])
        .map(|_| ())
        .map_err(|_| "Invalid branch name.".to_owned())
}

fn git_push_plan(root: &Path, branch: &str) -> Option<(String, String)> {
    if branch.is_empty() || branch.starts_with('-') {
        return None;
    }
    let config = |key: &str| git_quiet(root, &["config", "--get", key]).unwrap_or_default();
    let upstream_remote = config(&format!("branch.{branch}.remote"));
    if upstream_remote.is_empty() || upstream_remote == "." {
        return None;
    }
    let mut remote = config(&format!("branch.{branch}.pushRemote"));
    if remote.is_empty() {
        remote = config("remote.pushDefault");
    }
    if remote.is_empty() {
        remote = upstream_remote.clone();
    }
    let merge = config(&format!("branch.{branch}.merge"));
    let into = if remote == upstream_remote && merge.starts_with("refs/heads/") {
        merge.trim_start_matches("refs/heads/").to_owned()
    } else {
        branch.to_owned()
    };
    let remotes = git_quiet(root, &["remote"]).unwrap_or_default();
    if !valid_remote_name(&remote)
        || !remotes.lines().any(|name| name == remote)
        || !valid_branch_name(&into)
    {
        return None;
    }
    Some((remote, into))
}

fn git_perform_push(root: &Path, body: &Value) -> Result<String, String> {
    let branch = git_quiet(root, &["branch", "--show-current"])
        .filter(|branch| !branch.is_empty())
        .ok_or("Switch to a branch before pushing.")?;
    validate_git_branch(root, &branch)?;
    let remotes: Vec<String> = git_quiet(root, &["remote"])
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    if remotes.is_empty() {
        return Err("Add a remote in the Git panel before pushing.".to_owned());
    }
    let (remote, into, track) = if let Some(remote) = body["upstream"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if !valid_remote_name(remote) || !remotes.iter().any(|name| name == remote) {
            return Err("Choose a configured remote.".to_owned());
        }
        (remote.to_owned(), branch.clone(), true)
    } else if let Some((remote, into)) = git_push_plan(root, &branch) {
        (remote, into, false)
    } else {
        let remote = if remotes.iter().any(|name| name == "origin") {
            "origin".to_owned()
        } else {
            remotes[0].clone()
        };
        (remote, branch.clone(), true)
    };
    validate_git_branch(root, &into)?;
    if let Some(expect) = body["expect"].as_str().filter(|value| !value.is_empty()) {
        let expected = format!("{remote}/{into}");
        if expect != expected {
            return Err(format!(
                "The push target changed to {expected} after you confirmed. Nothing was pushed; check the branch and remote, then push again."
            ));
        }
    }
    let refspec = format!("refs/heads/{branch}:refs/heads/{into}");
    let mut args = vec![
        "-c",
        "protocol.ext.allow=never",
        "push",
        "--receive-pack=git-receive-pack",
    ];
    if track {
        args.push("--set-upstream");
    }
    args.extend(["--", remote.as_str(), refspec.as_str()]);
    git_command(root, &args)
}

fn git_status_rows(root: &Path) -> Result<Vec<Value>, String> {
    let output = Command::new("git")
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.quotePath=false",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=normal",
            "--ignore-submodules=dirty",
        ])
        .current_dir(root)
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    let fields: Vec<&[u8]> = output.stdout.split(|byte| *byte == 0).collect();
    let mut rows = Vec::new();
    let mut index = 0usize;
    while index < fields.len() {
        let entry = fields[index];
        index += 1;
        if entry.len() < 3 {
            continue;
        }
        let state_index = (entry[0] as char).to_string();
        let state_worktree = (entry[1] as char).to_string();
        let path = String::from_utf8_lossy(&entry[3..]).into_owned();
        let mut from = Value::Null;
        if (matches!(entry[0], b'R' | b'C') || matches!(entry[1], b'R' | b'C'))
            && index < fields.len()
        {
            from = json!(String::from_utf8_lossy(fields[index]).into_owned());
            index += 1;
        }
        rows.push(json!({
            "index": state_index,
            "worktree": state_worktree,
            "path": path,
            "from": from,
        }));
    }
    let names = git_filter_names(root);
    if !names.is_empty() && !rows.is_empty() {
        let paths: Vec<String> = rows
            .iter()
            .filter_map(|row| row["path"].as_str().map(str::to_owned))
            .collect();
        let filtered = git_filtered_paths(root, &names, &paths);
        for row in &mut rows {
            let path = row["path"].as_str().unwrap_or("");
            let worktree = row["worktree"].as_str().unwrap_or(" ");
            if filtered.contains(path) && !matches!(worktree, "?" | "D") {
                row["unchecked"] = json!(true);
            }
        }
    }
    Ok(rows)
}

fn git_worktree_entries(root: &Path) -> Vec<Value> {
    let raw = git_quiet(root, &["worktree", "list", "--porcelain"]).unwrap_or_default();
    let mut rows = Vec::new();
    for block in raw.split("\n\n") {
        let mut entry = serde_json::Map::new();
        for line in block.lines() {
            if line.trim().is_empty() {
                continue;
            }
            if let Some((key, value)) = line.split_once(' ') {
                entry.insert(key.to_owned(), json!(value));
            } else {
                entry.insert(line.to_owned(), json!(true));
            }
        }
        if entry.contains_key("worktree") {
            if let Some(branch) = entry.get("branch").and_then(Value::as_str) {
                entry.insert(
                    "branch".to_owned(),
                    json!(branch.trim_start_matches("refs/heads/")),
                );
            }
            rows.push(Value::Object(entry));
        }
    }
    rows
}

fn git_status_payload(cwd: &Path) -> Result<Value, String> {
    git_status_payload_limit(cwd, 100)
}

pub(super) fn git_status_payload_limit(cwd: &Path, limit: usize) -> Result<Value, String> {
    let root = git_root_for(cwd)?;
    let files = git_status_rows(&root)?;
    let branch = git_quiet(&root, &["branch", "--show-current"]).unwrap_or_default();
    let branches: Vec<String> = git_quiet(
        &root,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    )
    .unwrap_or_default()
    .lines()
    .map(str::to_owned)
    .collect();
    let limit_arg = format!("-{}", limit.clamp(1, 500));
    let log_raw = git_quiet(
        &root,
        &["log", &limit_arg, "--format=%h%x09%an%x09%ar%x09%s"],
    )
    .unwrap_or_default();
    let commits: Vec<Value> = log_raw
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(4, '\t');
            let hash = parts.next()?;
            Some(json!({
                "hash": hash,
                "author": parts.next().unwrap_or(""),
                "relative": parts.next().unwrap_or(""),
                "subject": parts.next().unwrap_or(""),
            }))
        })
        .collect();
    let upstream =
        git_quiet(&root, &["rev-parse", "--abbrev-ref", "@{upstream}"]).unwrap_or_default();
    let (mut ahead, mut behind) = (0u64, 0u64);
    if !upstream.is_empty()
        && let Some(counts) = git_quiet(
            &root,
            &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"],
        )
    {
        let parts: Vec<&str> = counts.split_whitespace().collect();
        if parts.len() == 2 {
            ahead = parts[0].parse().unwrap_or(0);
            behind = parts[1].parse().unwrap_or(0);
        }
    }
    let worktrees = git_worktree_entries(&root);
    let remotes: Vec<String> = git_quiet(&root, &["remote"])
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    let stashes: Vec<String> = git_quiet(&root, &["stash", "list"])
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    let push_to = if upstream.is_empty() {
        String::new()
    } else {
        git_push_plan(&root, &branch)
            .map(|(remote, into)| format!("{remote}/{into}"))
            .unwrap_or_default()
    };
    Ok(json!({
        "root": root.to_string_lossy(),
        "branch": branch,
        "branches": branches,
        "files": files,
        "commits": commits,
        "log": log_raw,
        "upstream": upstream,
        "ahead": ahead,
        "behind": behind,
        "worktrees": worktrees,
        "push_to": push_to,
        "remotes": remotes,
        "stashes": stashes,
    }))
}

pub(super) fn git_diff_payload(
    cwd: &Path,
    raw_path: &str,
    staged: bool,
    untracked: bool,
) -> Result<Value, String> {
    let root = git_root_for(cwd)?;
    let relative = raw_path.trim().trim_start_matches("./");
    if relative.is_empty()
        || Path::new(relative).is_absolute()
        || relative
            .split(['/', '\\'])
            .any(|part| part == ".." || part == ".git")
    {
        return Err("Invalid repository path.".to_owned());
    }
    let patch = if untracked {
        let file = root.join(relative);
        let meta = std::fs::metadata(&file).map_err(|error| error.to_string())?;
        if !meta.is_file() || meta.len() > 1_000_000 {
            "This file is too large to show as a diff.".to_owned()
        } else {
            let bytes = std::fs::read(&file).map_err(|error| error.to_string())?;
            if bytes.iter().take(8192).any(|byte| *byte == 0) {
                "Binary file. Open the file preview instead.".to_owned()
            } else {
                String::from_utf8_lossy(&bytes)
                    .lines()
                    .map(|line| format!("+{line}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
    } else {
        let mut args = vec![
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--ignore-submodules=dirty",
        ];
        if staged {
            args.push("--cached");
        }
        args.push("--");
        args.push(relative);
        git_command(&root, &args)?
    };
    let cut = patch.chars().count() > 400_000;
    let capped: String = patch.chars().take(400_000).collect();
    Ok(json!({"patch": capped, "cut": cut, "path": relative}))
}

pub(super) fn git_commit_payload(cwd: &Path, revision: &str) -> Result<Value, String> {
    let revision = revision.trim();
    if revision.len() < 4
        || revision.len() > 64
        || !revision.chars().all(|ch| ch.is_ascii_hexdigit())
    {
        return Err("Invalid commit ID.".to_owned());
    }
    let root = git_root_for(cwd)?;
    let patch = git_command(
        &root,
        &[
            "show",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            revision,
            "--",
        ],
    )?;
    let cut = patch.chars().count() > 400_000;
    let capped: String = patch.chars().take(400_000).collect();
    Ok(json!({"patch": capped, "cut": cut}))
}

pub(super) fn git_summary_payload(cwd: &Path) -> Result<Value, String> {
    let root = git_root_for(cwd)?;
    let status = git_status_payload(cwd)?;
    let branch = status["branch"].as_str().unwrap_or("").to_owned();
    let default = git_default_branch(&root).unwrap_or_default();
    let changes = status["files"].as_array().map_or(0, Vec::len);
    let worktrees = status["worktrees"].clone();
    let main_worktree = worktrees
        .get(0)
        .and_then(|entry| entry["worktree"].as_str())
        .map(str::to_owned);
    let is_worktree = main_worktree
        .as_deref()
        .is_some_and(|main| std::fs::canonicalize(main).ok() != std::fs::canonicalize(&root).ok());
    let origin = git_quiet(&root, &["remote", "get-url", "origin"]).unwrap_or_default();
    let web = github_web_url(&origin);
    Ok(json!({
        "root": root.to_string_lossy(),
        "branch": branch,
        "default": default,
        "upstream": status["upstream"],
        "ahead": status["ahead"],
        "behind": status["behind"],
        "changes": changes,
        "dirty": changes > 0,
        "worktrees": worktrees,
        "worktree": is_worktree,
        "main": main_worktree,
        "gh": find_program("gh").is_some(),
        "web": web,
    }))
}

pub(super) fn session_project_path(meta: &crate::SessionMeta) -> String {
    if let Some(project) = meta
        .project
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        return project.to_owned();
    }
    let dotgit = Path::new(&meta.cwd).join(".git");
    if dotgit.is_file()
        && let Ok(text) = std::fs::read_to_string(&dotgit)
        && let Some(gitdir) = text.lines().find_map(|line| line.strip_prefix("gitdir:"))
    {
        let gitdir = PathBuf::from(gitdir.trim());
        let gitdir = if gitdir.is_absolute() {
            gitdir
        } else {
            Path::new(&meta.cwd).join(gitdir)
        };
        let raw = gitdir.to_string_lossy();
        if let Some((main, _)) = raw.split_once("/.git/worktrees/")
            && Path::new(main).is_dir()
        {
            return main.to_owned();
        }
    }
    meta.cwd.trim().to_owned()
}

pub(super) fn git_workflow(host: &GeneralHost, cwd: &Path, body: &Value) -> Result<Value, String> {
    let action = body["action"].as_str().unwrap_or("");
    let confirm = body["confirm"].as_bool() == Some(true);
    let output = match action {
        "commit" => {
            let message = body["message"].as_str().unwrap_or("").trim();
            if message.is_empty() {
                return Err("Write a commit message.".to_owned());
            }
            git_command(cwd, &["add", "-A", "--", "."])?;
            git_command(cwd, &["commit", "-m", message])?
        }
        "commit-all" => {
            let message = body["message"].as_str().unwrap_or("").trim();
            let message = if message.is_empty() {
                "Update files"
            } else {
                message
            };
            git_command(cwd, &["add", "-A", "--", "."])?;
            git_command(cwd, &["commit", "-m", message])?
        }
        "commit-push" => {
            if !confirm {
                return Err("Confirm the push.".to_owned());
            }
            let message = body["message"].as_str().unwrap_or("").trim();
            let message = if message.is_empty() {
                "Update files"
            } else {
                message
            };
            let root = git_root_for(cwd)?;
            git_command(&root, &["add", "-A", "--", "."])?;
            let clean = git_quiet(&root, &["status", "--porcelain"])
                .is_some_and(|status| status.trim().is_empty());
            let mut out = if clean {
                String::new()
            } else {
                git_command(&root, &["commit", "-m", message])?
            };
            out.push_str(&git_perform_push(&root, body)?);
            out
        }
        "push" | "push-auto" => {
            if !confirm {
                return Err("Confirm the push.".to_owned());
            }
            git_perform_push(&git_root_for(cwd)?, body)?
        }
        "fetch" => {
            if !confirm {
                return Err("Confirm the remote operation.".to_owned());
            }
            git_command(cwd, &["fetch"])?
        }
        "pull" => {
            if !confirm {
                return Err("Confirm the remote operation.".to_owned());
            }
            git_command(cwd, &["pull", "--ff-only"])?
        }
        "branch" => {
            let root = git_root_for(cwd)?;
            let name = body["name"].as_str().unwrap_or("").trim();
            validate_git_branch(&root, name)?;
            git_command(&root, &["checkout", "-b", name])?
        }
        "checkout" | "switch" => {
            let root = git_root_for(cwd)?;
            let name = body["name"].as_str().unwrap_or("").trim();
            validate_git_branch(&root, name)?;
            git_command(&root, &["checkout", name])?
        }
        "merge" => {
            let root = git_root_for(cwd)?;
            let name = body["name"].as_str().unwrap_or("").trim();
            validate_git_branch(&root, name)?;
            git_command(&root, &["merge", "--no-edit", name])?
        }
        "branch-delete" => {
            if !confirm {
                return Err("Confirm deleting the branch.".to_owned());
            }
            let root = git_root_for(cwd)?;
            let name = body["name"].as_str().unwrap_or("").trim();
            validate_git_branch(&root, name)?;
            git_command(&root, &["branch", "--delete", "--", name])?
        }
        "stage" => {
            let paths = valid_git_paths(body)?;
            let mut args = vec!["add", "--"];
            args.extend(paths.iter().map(String::as_str));
            git_command(cwd, &args)?
        }
        "unstage" => {
            let paths = valid_git_paths(body)?;
            let mut args = vec!["reset", "-q", "HEAD", "--"];
            args.extend(paths.iter().map(String::as_str));
            if let Ok(out) = git_command(cwd, &args) {
                out
            } else {
                let mut args = vec!["rm", "--cached", "--quiet", "--"];
                args.extend(paths.iter().map(String::as_str));
                git_command(cwd, &args)?
            }
        }
        "discard" => {
            if !confirm {
                return Err("Confirm discarding these changes.".to_owned());
            }
            let paths = valid_git_paths(body)?;
            let mut args = vec!["restore", "--worktree", "--"];
            args.extend(paths.iter().map(String::as_str));
            if let Ok(out) = git_command(cwd, &args) {
                out
            } else {
                let mut args = vec!["checkout", "--"];
                args.extend(paths.iter().map(String::as_str));
                git_command(cwd, &args)?
            }
        }
        "stash" => git_command(cwd, &["stash", "push", "-u"])?,
        "stash-pop" => git_command(cwd, &["stash", "pop"])?,
        "remote-add" => {
            if !confirm {
                return Err("Confirm the remote configuration change.".to_owned());
            }
            let name = body["name"].as_str().unwrap_or("").trim();
            let url = body["url"].as_str().unwrap_or("").trim();
            if name.is_empty()
                || !name
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
            {
                return Err("Choose a valid remote name.".to_owned());
            }
            if !(url.starts_with("https://")
                || url.starts_with("git@")
                || url.starts_with("ssh://"))
            {
                return Err("Use an HTTPS, SSH or user@host:repository Git URL.".to_owned());
            }
            git_command(cwd, &["remote", "add", name, url])?
        }
        "remote-remove" => {
            if !confirm {
                return Err("Confirm the remote configuration change.".to_owned());
            }
            let name = body["name"].as_str().unwrap_or("").trim();
            if name.is_empty() {
                return Err("Choose a remote name.".to_owned());
            }
            git_command(cwd, &["remote", "remove", name])?
        }
        "worktree-add" => {
            let name = body["branch"]
                .as_str()
                .or_else(|| body["name"].as_str())
                .unwrap_or("")
                .trim();
            if !valid_branch_name(name) {
                return Err("Invalid branch name.".to_owned());
            }
            let root = git_root_for(cwd)?;
            validate_git_branch(&root, name)?;
            let existing = git_quiet(
                &root,
                &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
            )
            .unwrap_or_default();
            if existing.lines().any(|branch| branch == name) {
                return Err(format!(
                    "A branch named {name} already exists. Choose another name."
                ));
            }
            let repo_name = root
                .file_name()
                .map(|value| safe_filename(&value.to_string_lossy()))
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "repository".to_owned());
            let parent = host.home().join("worktrees").join(repo_name);
            let _ = std::fs::create_dir_all(&parent);
            let stray = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.subsec_micros())
                .unwrap_or(0);
            let target = parent.join(format!(
                "{}-{:06x}",
                safe_filename(name).chars().take(60).collect::<String>(),
                stray & 0xff_ffff
            ));
            let out = git_command(
                &root,
                &[
                    "worktree",
                    "add",
                    "-b",
                    name,
                    target.to_string_lossy().as_ref(),
                ],
            )?;
            return Ok(json!({"output": out, "path": target.to_string_lossy()}));
        }
        "worktree-remove" => {
            if !confirm {
                return Err("Confirm removing the worktree.".to_owned());
            }
            let raw = body["path"].as_str().unwrap_or("").trim();
            let root = git_root_for(cwd)?;
            let target = Path::new(raw)
                .canonicalize()
                .map_err(|_| "Unknown worktree.".to_owned())?;
            let worktrees = git_worktree_entries(&root);
            if !worktrees.iter().any(|entry| {
                entry["worktree"]
                    .as_str()
                    .and_then(|path| Path::new(path).canonicalize().ok())
                    == Some(target.clone())
            }) {
                return Err("Unknown worktree.".to_owned());
            }
            if Some(target.clone()) == root.canonicalize().ok() {
                return Err("Cannot remove the current worktree.".to_owned());
            }
            let target_text = target.to_string_lossy().into_owned();
            let active = host.session_index().unwrap_or_default();
            if active
                .iter()
                .any(|meta| canonical_path_string(&meta.cwd) == target_text)
            {
                return Err(
                    "Move active conversations to Trash before removing their worktree.".to_owned(),
                );
            }
            git_command(
                &root,
                &[
                    "worktree",
                    "remove",
                    "--",
                    target.to_string_lossy().as_ref(),
                ],
            )?
        }
        "commit-show" => {
            let revision = body["commit"].as_str().unwrap_or("").trim();
            if revision.len() < 4
                || revision.len() > 64
                || !revision.chars().all(|ch| ch.is_ascii_hexdigit())
            {
                return Err("Invalid commit ID.".to_owned());
            }
            git_command(
                cwd,
                &[
                    "show",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-color",
                    revision,
                    "--",
                ],
            )?
        }
        "create-pr" => {
            if !confirm {
                return Err("Confirm the pull request preparation.".to_owned());
            }
            let branch = git_quiet(cwd, &["branch", "--show-current"])
                .filter(|branch| !branch.is_empty())
                .ok_or("Create a branch for this work first.".to_owned())?;
            let root = git_root_for(cwd)?;
            validate_git_branch(&root, &branch)?;
            let default = git_default_branch(&root).unwrap_or_else(|| "main".to_owned());
            if branch == default {
                return Err(format!(
                    "Create a branch for this work first: pull requests go into {default}."
                ));
            }
            let message = body["message"].as_str().unwrap_or("").trim();
            if !message.is_empty() {
                git_command(cwd, &["add", "-A", "--", "."])?;
                git_command(cwd, &["commit", "-m", message])?;
            }
            let upstream = git_quiet(cwd, &["rev-parse", "--abbrev-ref", "@{upstream}"]);
            let ahead = git_quiet(cwd, &["rev-list", "--count", "@{upstream}..HEAD"])
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(0)
                > 0;
            if upstream.is_none() || ahead {
                let remotes = git_quiet(cwd, &["remote"]).unwrap_or_default();
                let remote = if remotes.lines().any(|name| name == "origin") {
                    "origin".to_owned()
                } else {
                    remotes.lines().next().unwrap_or("").to_owned()
                };
                if remote.is_empty() {
                    return Err("Add a remote before opening a pull request.".to_owned());
                }
                git_command(cwd, &["push", "-u", &remote, "HEAD"])?;
            }
            let title = body["title"].as_str().unwrap_or("").trim();
            let pr_body = body["body"].as_str().unwrap_or("").trim();
            if let Some(gh) = find_program("gh") {
                let mut command = Command::new(gh);
                command
                    .arg("pr")
                    .arg("create")
                    .arg("--head")
                    .arg(&branch)
                    .arg("--base")
                    .arg(&default);
                if title.is_empty() {
                    command.arg("--fill");
                } else {
                    command
                        .arg("--title")
                        .arg(title.chars().take(300).collect::<String>())
                        .arg("--body")
                        .arg(pr_body.chars().take(20_000).collect::<String>());
                }
                let output = command
                    .current_dir(cwd)
                    .output()
                    .map_err(|error| error.to_string())?;
                let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
                let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
                if !output.status.success() {
                    return Err(format!(
                        "gh pr create failed: {}",
                        stderr.trim().chars().take(500).collect::<String>()
                    ));
                }
                let url = stdout
                    .split_whitespace()
                    .rev()
                    .find(|word| word.starts_with("https://"))
                    .unwrap_or("")
                    .to_owned();
                return Ok(json!({"url": url, "output": stdout, "created": true}));
            }
            let remote_url = git_quiet(cwd, &["remote", "get-url", "origin"]).unwrap_or_default();
            if let Some(web) = github_web_url(&remote_url) {
                return Ok(json!({
                    "url": format!("{web}/compare/{default}...{branch}?expand=1"),
                    "output": "",
                    "created": false,
                }));
            }
            return Err("Install the GitHub CLI (gh), or add a GitHub remote, to open a pull request from here.".to_owned());
        }
        "merge-back" => {
            if !confirm {
                return Err("Confirm the merge back to the main worktree.".to_owned());
            }
            let Some(main) = git_worktree_main(cwd) else {
                return Err("This conversation is not in a linked worktree.".to_owned());
            };
            let main_canonical = main.canonicalize().unwrap_or_else(|_| main.clone());
            let cwd_canonical = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
            if main_canonical == cwd_canonical {
                return Err("This conversation is not in a linked worktree.".to_owned());
            }
            let Some(branch) =
                git_quiet(cwd, &["branch", "--show-current"]).filter(|branch| !branch.is_empty())
            else {
                return Err("The worktree is not on a branch.".to_owned());
            };
            if !valid_branch_name(&branch) {
                return Err("Invalid branch name.".to_owned());
            }
            if !git_quiet(cwd, &["status", "--porcelain=v1", "--untracked-files=no"])
                .unwrap_or_default()
                .trim()
                .is_empty()
            {
                return Err(
                    "Commit the worktree's changes first: only commits are merged.".to_owned(),
                );
            }
            let Some(target) =
                git_quiet(&main, &["branch", "--show-current"]).filter(|target| !target.is_empty())
            else {
                return Err("The main folder is not on a branch.".to_owned());
            };
            if target == branch {
                return Err("The main folder has this branch checked out already.".to_owned());
            }
            if !git_quiet(&main, &["status", "--porcelain=v1", "--untracked-files=no"])
                .unwrap_or_default()
                .trim()
                .is_empty()
            {
                return Err(format!(
                    "The main folder ({}) has uncommitted changes. Commit or stash them, then merge again.",
                    main.display()
                ));
            }
            match git_command(&main, &["merge", "--no-ff", "--no-edit", &branch]) {
                Ok(output) => {
                    return Ok(json!({
                        "output": output,
                        "into": target,
                        "main": main.to_string_lossy(),
                        "branch": branch,
                    }));
                }
                Err(error) => {
                    let _ = git_command(&main, &["merge", "--abort"]);
                    return Err(format!(
                        "The merge into {target} conflicts, so it was undone; nothing changed in {}. Merge in a terminal to resolve it.\n\n{error}",
                        main.display()
                    ));
                }
            }
        }
        other => return Err(format!("unknown git action {other}")),
    };
    Ok(json!({"ok": true, "output": output}))
}

pub(super) fn git_command(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(["-c", "core.fsmonitor=false", "-c", "core.quotePath=false"])
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|error| format!("git could not run: {error}"))?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.trim().is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&stderr);
    }
    if output.status.success() {
        Ok(text)
    } else {
        Err(if text.trim().is_empty() {
            format!("git exited with {}", output.status.code().unwrap_or(-1))
        } else {
            text
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(cwd: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    #[tokio::test]
    async fn commit_push_stops_when_pre_commit_hook_rejects_the_commit() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let remote = tmp.path().join("remote.git");
        std::fs::create_dir(&remote).unwrap();
        run(&remote, &["init", "--bare", "--quiet"]);
        let repo = tmp.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        run(&repo, &["init", "--quiet", "-b", "main"]);
        run(&repo, &["config", "user.name", "Test"]);
        run(&repo, &["config", "user.email", "test@example.invalid"]);
        std::fs::write(repo.join("base.txt"), "base\n").unwrap();
        run(&repo, &["add", "-A", "--", "."]);
        run(&repo, &["commit", "--quiet", "-m", "base"]);
        run(
            &repo,
            &["remote", "add", "origin", remote.to_string_lossy().as_ref()],
        );
        let hook = repo.join(".git/hooks/pre-commit");
        std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(repo.join("next.txt"), "next\n").unwrap();
        let base = run(&repo, &["rev-parse", "HEAD"]);
        let home = tmp.path().join("home");
        let host = GeneralHost::open(&home).unwrap();
        let error = git_workflow(
            &host,
            &repo,
            &json!({"action": "commit-push", "message": "next", "confirm": true}),
        )
        .unwrap_err();
        assert!(!error.is_empty());
        assert_eq!(run(&repo, &["rev-parse", "HEAD"]), base);
        let refs = Command::new("git")
            .args(["--git-dir", remote.to_string_lossy().as_ref(), "show-ref"])
            .output()
            .unwrap();
        assert!(
            refs.stdout.is_empty(),
            "nothing may be pushed after a rejected commit"
        );
    }
}
