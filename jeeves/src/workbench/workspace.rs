//! Ownership lives outside project files. All changes to the set of workspace
//! references take the same short, synchronous lock across local processes.
use super::*;
use std::fs::{self, File};
use std::os::unix::fs::MetadataExt;

fn identity(path: &Path) -> io::Result<String> {
    let meta = path.symlink_metadata()?;
    if !meta.is_dir() {
        return Err(invalid("expected a workspace directory"));
    }
    Ok(format!("{}:{}", meta.dev(), meta.ino()))
}

impl GeneralHost {
    pub(crate) fn ownership_lock(&self) -> Result<File, String> {
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.inner.general_dir.join("workspace.lock"))
            .map_err(|e| e.to_string())?;
        lock.lock().map_err(|e| e.to_string())?;
        Ok(lock)
    }

    fn workspace_root(&self) -> io::Result<PathBuf> {
        let root = self.inner.general_dir.join("workspaces");
        identity(&root)?;
        root.canonicalize()
    }

    fn owner_path(&self, id: &str) -> io::Result<PathBuf> {
        self.session_path(id)?;
        Ok(self.inner.general_dir.join("workspace-owners").join(id))
    }

    pub(super) fn register_workspace(&self, id: &str, path: &Path) -> io::Result<()> {
        let owner = self.owner_path(id)?;
        fs::create_dir_all(owner.parent().unwrap())?;
        fs::write(owner, identity(path)?)
    }

    fn owned_workspace(&self, id: &str) -> io::Result<PathBuf> {
        let owner = self.owner_path(id)?;
        let root = self.workspace_root()?;
        let path = root.join(id);
        if path.parent() != Some(&root)
            || identity(&path)? != fs::read_to_string(owner)?
            || path.canonicalize()? != path
        {
            return Err(invalid("workspace ownership has changed"));
        }
        Ok(path)
    }

    fn check_references(&self, path: &Path, except: Option<&str>) -> io::Result<()> {
        let check = |meta: &SessionMeta| {
            let cwd = Path::new(&meta.cwd);
            if !cwd.is_absolute() {
                return Err(invalid("invalid session directory"));
            }
            // A removed folder can still have an existing symlinked parent.
            // Walk up only for missing components. All other errors block retirement.
            let mut current = cwd;
            let resolved = loop {
                match current.canonicalize() {
                    Ok(folder) => break folder,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        current = current.parent().ok_or(e)?;
                    }
                    Err(e) => return Err(e),
                }
            };
            if cwd.starts_with(path) || resolved.starts_with(path) {
                return Err(io::Error::new(
                    io::ErrorKind::ResourceBusy,
                    "This workspace is still owned by a conversation or Trash entry.",
                ));
            }
            Ok(())
        };
        for meta in self.inner.store.list()? {
            if Some(meta.id.as_str()) != except {
                check(&meta)?;
            }
        }
        // Check the on-disk source too, including a session saved just before
        // a crash between writing its file and updating the index.
        #[derive(Deserialize)]
        struct Header {
            meta: SessionMeta,
        }
        for kind in ["sessions", "trash"] {
            let entries = match fs::read_dir(self.inner.general_dir.join(kind)) {
                Ok(entries) => entries,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            for entry in entries {
                let entry = entry?;
                if entry.file_type()?.is_file() {
                    continue;
                }
                let file = entry.path().join("session.json");
                if !entry.file_type()?.is_dir() || !file.symlink_metadata()?.is_file() {
                    return Err(invalid("invalid session reference"));
                }
                let header: Header =
                    serde_json::from_reader(std::io::BufReader::new(File::open(file)?))?;
                if entry.file_name() != std::ffi::OsStr::new(&header.meta.id) {
                    return Err(invalid("session ID does not match directory"));
                }
                if kind == "sessions" && Some(header.meta.id.as_str()) == except {
                    continue;
                }
                check(&header.meta)?;
            }
        }
        Ok(())
    }

    /// Move an unowned workspace out of circulation. Never recursively remove
    /// a path supplied by a client. The returned directory remains recoverable.
    pub fn cleanup_workspace(&self, id: &str) -> io::Result<PathBuf> {
        let _lock = self.ownership_lock().map_err(io::Error::other)?;
        let path = self.owned_workspace(id)?;
        self.check_references(&path, None)?;
        let archive = self.inner.general_dir.join("retired-workspaces");
        fs::create_dir_all(&archive)?;
        identity(&archive)?;
        let destination = archive.join(id);
        if destination.try_exists()? || self.owned_workspace(id)? != path {
            return Err(invalid("workspace changed during cleanup"));
        }
        fs::rename(path, &destination)?;
        Ok(destination)
    }

    pub async fn promote_workspace(&self, id: &str, destination: &Path) -> io::Result<()> {
        let slot = self.slot(id).await.map_err(io::Error::other)?;
        let mut session = slot.lock().await;
        let _writer = session.begin_update().map_err(io::Error::other)?;
        let _lock = self.ownership_lock().map_err(io::Error::other)?;
        let source = self.owned_workspace(id)?;
        if source != Path::new(&session.stored.meta.cwd) || destination.try_exists()? {
            return Err(invalid("workspace or destination changed"));
        }
        self.check_active_work(id).map_err(io::Error::other)?;
        self.check_references(&source, Some(id))?;
        fs::rename(&source, destination)?;
        let target = destination.canonicalize()?;
        self.relocate_locked(&mut session, &target).map_err(|err| {
            io::Error::other(format!("files moved to {}: {err}", target.display()))
        })?;
        // Leave a registered, empty directory for the existing cleanup action.
        fs::create_dir(&source)?;
        self.register_workspace(id, &source)
    }
}

impl GeneralHost {
    /// Project scripts from `config.json` (`project_scripts`), migrating a
    /// legacy `projects.json` entry on read/save when present.
    pub fn project_scripts(&self, project: &str) -> Vec<Value> {
        let config = self.config();
        if let Some(items) = config.project_scripts.get(project) {
            return items.clone();
        }
        let legacy = crate::workbench::state::read_value(&crate::workbench::state::scripts_path(
            &self.inner.general_dir,
        ));
        legacy
            .get(project)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub fn save_project_scripts(
        &self,
        project: &str,
        items: Option<Vec<Value>>,
    ) -> Result<Vec<Value>, String> {
        let clean = items.unwrap_or_default();
        self.configure(|config| {
            // An empty entry suppresses a legacy script without deleting the source file.
            config
                .project_scripts
                .insert(project.to_owned(), clean.clone());
        })
        .map_err(|e| e.to_string())?;
        Ok(clean)
    }

    pub fn workspace_prefs(&self) -> crate::workbench::state::WorkspacePrefs {
        crate::workbench::state::load_prefs(&self.inner.general_dir)
    }

    pub fn update_workspace_prefs(
        &self,
        update: impl FnOnce(&mut crate::workbench::state::WorkspacePrefs),
    ) -> Result<crate::workbench::state::WorkspacePrefs, String> {
        crate::workbench::state::update_prefs(&self.inner.general_dir, update)
    }

    pub async fn create_session(
        &self,
        cwd: &Path,
        title: Option<&str>,
    ) -> Result<GeneralSessionView, String> {
        self.create_session_with_shell(cwd, title, ShellMode::Native)
            .await
    }

    pub async fn create_session_with_shell(
        &self,
        cwd: &Path,
        title: Option<&str>,
        shell: ShellMode,
    ) -> Result<GeneralSessionView, String> {
        let now = now_ms();
        let id = format!("{:x}-{:x}", now, NEXT_ID.fetch_add(1, Ordering::Relaxed));
        self.create_session_at(id, cwd, title, shell).await
    }

    /// A session over a private workspace folder under `$JEEVES_HOME/general/workspaces`.
    pub async fn create_workspace_session(
        &self,
        title: Option<&str>,
    ) -> Result<GeneralSessionView, String> {
        self.create_workspace_with_shell(title, ShellMode::Native)
            .await
    }

    pub async fn create_workspace_with_shell(
        &self,
        title: Option<&str>,
        shell: ShellMode,
    ) -> Result<GeneralSessionView, String> {
        match shell {
            ShellMode::Isolated if !Self::isolation_available() => {
                return Err("Isolated shell is unavailable on this host.".into());
            }
            ShellMode::Container if !Self::container_available() => {
                return Err(
                    "Container isolation requires docker or podman and JEEVES_CONTAINER_IMAGE; refusing native fallback."
                        .into(),
                );
            }
            _ => {}
        }
        let now = now_ms();
        let id = format!("{:x}-{:x}", now, NEXT_ID.fetch_add(1, Ordering::Relaxed));
        let cwd = self.inner.general_dir.join("workspaces").join(&id);
        {
            let _lock = self.ownership_lock()?;
            let root = cwd.parent().unwrap();
            std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
            if root.is_symlink() {
                return Err("invalid workspace root".into());
            }
            std::fs::create_dir(&cwd).map_err(|e| e.to_string())?;
            self.register_workspace(&id, &cwd)
                .map_err(|e| e.to_string())?;
        }
        self.create_session_at(id, &cwd, title.or(Some("New workspace")), shell)
            .await
    }

    /// Create a new isolated linked worktree of *project* on a new branch and
    /// open a session in it. The main project groups the conversation.
    pub async fn create_worktree_session(
        &self,
        project: &Path,
        branch: &str,
        base: Option<&str>,
    ) -> Result<GeneralSessionView, String> {
        let project = project
            .canonicalize()
            .map_err(|error| format!("workspace is not available: {error}"))?;
        let run_git = |args: &[&str]| -> Result<String, String> {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(&project)
                .output()
                .map_err(|error| format!("git could not run: {error}"))?;
            if output.status.success() {
                Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
            } else {
                Err(format!(
                    "git {} failed: {}",
                    args.first().unwrap_or(&""),
                    String::from_utf8_lossy(&output.stderr).trim()
                ))
            }
        };
        let root = PathBuf::from(run_git(&["rev-parse", "--show-toplevel"])?)
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let branch = branch.trim();
        if branch.is_empty()
            || branch.len() > 200
            || branch.starts_with('-')
            || !branch
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-' | '/'))
            || branch
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err("Invalid branch name.".to_owned());
        }
        run_git(&["check-ref-format", "--branch", branch])?;
        let existing = run_git(&["for-each-ref", "--format=%(refname:short)", "refs/heads"])?;
        if existing.lines().any(|name| name == branch) {
            return Err(format!(
                "A branch named {branch} already exists. Choose another name."
            ));
        }
        let base = base.map(str::trim).filter(|value| !value.is_empty());
        if let Some(base) = base {
            if base.starts_with('-') {
                return Err("Invalid base branch.".to_owned());
            }
            run_git(&[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{base}^{{commit}}"),
            ])?;
        }
        let sanitize = |value: &str| -> String {
            let clean: String = value
                .chars()
                .map(|ch| {
                    if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                        ch
                    } else {
                        '-'
                    }
                })
                .collect();
            let clean = clean.trim_matches('-').to_owned();
            if clean.is_empty() {
                "workspace".to_owned()
            } else {
                clean
            }
        };
        let repo_name = root
            .file_name()
            .map(|name| sanitize(&name.to_string_lossy()))
            .unwrap_or_else(|| "repository".to_owned());
        let parent = self.home().join("worktrees").join(repo_name);
        std::fs::create_dir_all(&parent).map_err(|error| error.to_string())?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0);
        let wide = sanitize(branch);
        let wide = wide.chars().take(60).collect::<String>();
        let target = parent.join(format!("{wide}-{:06x}", nanos % 0xff_ffff));
        let target_text = target.to_string_lossy().into_owned();
        let args: Vec<&str> = match base {
            Some(base) => vec!["worktree", "add", "-b", branch, &target_text, base],
            None => vec!["worktree", "add", "-b", branch, &target_text],
        };
        run_git(&args)?;
        let view = self.create_session(&target, None).await?;
        let slot = self.slot(&view.meta.id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        guard.stored.meta.project = Some(root.to_string_lossy().into_owned());
        guard.stored.meta.worktree = Some(WorktreeMeta {
            project: root.to_string_lossy().into_owned(),
            branch: branch.to_owned(),
            base: base.unwrap_or("").to_owned(),
        });
        self.save_session(&mut guard)?;
        let view = guard.stored.view();
        drop(guard);
        // Run project setup scripts (marked `setup`) in fresh worktrees.
        let project_key = root.to_string_lossy().into_owned();
        for item in self.project_scripts(&project_key) {
            if item["setup"].as_bool() == Some(true)
                && let Some(command) = item["command"].as_str()
                && let Ok(fresh) = target.canonicalize()
            {
                let _ = self.run_shell(&fresh, command).await;
            }
        }
        Ok(view)
    }

    /// Run a person's `!` shell command; when shared and kernel state exists,
    /// add the command/output as user context for the next model call.
    pub async fn run_shell_command(
        &self,
        id: &str,
        command: &str,
        share: bool,
    ) -> Result<Value, String> {
        self.manual_command(id, command, share, None).await
    }

    pub(super) async fn manual_command(
        &self,
        id: &str,
        command: &str,
        share: bool,
        check_revision: Option<&str>,
    ) -> Result<Value, String> {
        let command = command.trim();
        if command.is_empty() || command.chars().count() > 20_000 {
            return Err("There is no command.".to_owned());
        }
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        let cwd = PathBuf::from(&guard.stored.meta.cwd);
        self.validate_shell(guard.stored.meta.shell, &cwd)?;
        // Acquire both owners before a manual command can affect the workspace.
        let location = Snapshots::location(&self.inner.general_dir.join("snapshots"), &cwd)
            .map_err(|e| e.to_string())?;
        let _workspace = location.turn_guard().map_err(|e| e.to_string())?;
        guard.ensure_settled()?;
        let revision = if let Some(expected) = check_revision {
            let cp = guard
                .stored
                .checkpoints
                .last()
                .filter(|cp| cp.revision().as_deref() == Some(expected))
                .ok_or("Turn changed. Refresh changes first.")?;
            let after = cp.after.as_ref().ok_or("Missing final snapshot.")?;
            if cp.snapshot.is_none()
                || cp.evidence.is_none()
                || !location.matches(after).map_err(|e| e.to_string())?
            {
                return Err("No matching snapshot. Review workspace changes first.".into());
            }
            Some(after.clone())
        } else {
            None
        };
        let mut journal = guard.journal("Manual command");
        journal
            .begin("manual", command)
            .map_err(|e| e.to_string())?;
        let logs = guard.path.with_file_name("outputs");
        let shell = guard.stored.meta.shell;
        let (output, rc) = self
            .execute_shell_raw(
                &cwd,
                command,
                shell,
                (shell != ShellMode::Native).then_some(logs.as_path()),
            )
            .await?;
        let receipt = rc.map_or(CommandOutcome::NoExitCode, CommandOutcome::Exit);
        journal
            .observed("manual", &format!("{receipt}\n{output}"), receipt)
            .map_err(|e| e.to_string())?;
        let mut verification = None;
        if let Some(after) = revision {
            let evidence = guard
                .stored
                .checkpoints
                .last_mut()
                .and_then(|cp| cp.evidence.as_mut())
                .ok_or("Missing turn evidence.")?;
            evidence.record_check(command, location.matches(&after).ok(), rc);
            verification = Some(evidence.verification.clone());
        }
        let mut shared = false;
        if share && let Some(state) = guard.stored.state.as_mut() {
            let shared_text = format!(
                "I ran this command myself:\n$ {command}\n{}\n",
                output.trim_end()
            );
            shared = state.append_input(json!({"role": "user", "content": shared_text}));
        }
        guard.stored.suggestion = None;
        guard.stored.transcript.push(TranscriptEntry::Shell {
            command: command.to_owned(),
            output: output.clone(),
            rc,
            shared,
        });
        guard.stored.meta.updated_at = now_ms();
        self.save_session(&mut guard)?;
        guard.clear_progress()?;
        Ok(json!({
            "command": command,
            "output": output,
            "rc": rc,
            "shared": shared,
            "verification": verification,
        }))
    }

    pub async fn relocate_session(
        &self,
        id: &str,
        cwd: &Path,
    ) -> Result<GeneralSessionView, String> {
        let cwd = cwd
            .canonicalize()
            .map_err(|error| format!("workspace is not available: {error}"))?;
        if !cwd.is_dir() {
            return Err("workspace must be a directory".to_owned());
        }
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        let _lock = self.ownership_lock()?;
        if !cwd.is_dir() {
            return Err("workspace no longer exists".into());
        }
        self.check_active_work(id)?;
        self.relocate_locked(&mut guard, &cwd)
    }

    fn relocate_locked(
        &self,
        guard: &mut SessionSlot,
        cwd: &Path,
    ) -> Result<GeneralSessionView, String> {
        self.validate_shell(guard.stored.meta.shell, cwd)?;
        guard.stored.meta.cwd = cwd.to_string_lossy().into_owned();
        guard.stored.meta.updated_at = now_ms();
        // Checkpoints belong to the old folder's snapshot store.
        guard.stored.checkpoints.clear();
        guard.stored.last_before = None;
        guard.stored.last_after = None;
        guard.stored.undo_after = None;
        guard.stored.undo_paths.clear();
        guard.stored.undo_expected = None;
        self.save_session(guard)?;
        Ok(guard.stored.view())
    }

    async fn create_session_at(
        &self,
        id: String,
        cwd: &Path,
        title: Option<&str>,
        shell: ShellMode,
    ) -> Result<GeneralSessionView, String> {
        let ownership = self.ownership_lock()?;
        let cwd = std::path::absolute(cwd).map_err(|error| error.to_string())?;
        let cwd = cwd
            .canonicalize()
            .map_err(|error| format!("workspace is not available: {error}"))?;
        if !cwd.is_dir() {
            return Err("workspace must be a directory".to_owned());
        }
        self.validate_shell(shell, &cwd)?;
        let now = now_ms();
        let config = self.config();
        let meta = SessionMeta {
            decision_id: None,
            shell,
            id: id.clone(),
            title: title.unwrap_or("New session").trim().to_owned(),
            cwd: cwd.to_string_lossy().into_owned(),
            provider: config.provider.as_str().to_owned(),
            model: config.model.clone(),
            created_at: now,
            updated_at: now,
            model_calls: 0,
            input_tokens: 0,
            cached_tokens: 0,
            output_tokens: 0,
            pinned: false,
            archived: false,
            cost_usd: 0.0,
            cost_known: false,
            project: None,
            worktree: None,
        };
        let path = self.session_path(&id).map_err(|error| error.to_string())?;
        let settings = self.settings();
        let stored = StoredSession {
            meta: meta.clone(),
            config: Some(config.clone()),
            progress_updates: Some(settings.progress_updates),
            confirm_all: settings.confirm_all,
            next_question: settings.next_question,
            ..Default::default()
        };
        SessionSlot::create(stored, path).map_err(|error| error.to_string())?;
        self.inner
            .store
            .upsert(&meta)
            .map_err(|error| error.to_string())?;
        drop(ownership);
        let hooks = self.session_hooks(shell);
        if !hooks.on_session_start.trim().is_empty() {
            let event = crate::workbench::hooks::event(
                "on_session_start",
                json!({"session": meta.id, "cwd": cwd.to_string_lossy()}),
            );
            let _ = crate::workbench::hooks::run(
                &hooks.on_session_start,
                "on_session_start",
                &event,
                &cwd,
            )
            .await;
        }
        Ok(GeneralSessionView {
            meta,
            transcript: Vec::new(),
        })
    }

    /// Run a host shell command for a `!command` shortcut in the terminal UI.
    async fn execute_shell_raw(
        &self,
        cwd: &Path,
        command: &str,
        shell: ShellMode,
        restricted_logs: Option<&Path>,
    ) -> Result<(String, Option<i64>), String> {
        let command = command.trim();
        if command.is_empty() {
            return Err("command is empty".to_owned());
        }
        let (process, _scratch) = if shell == ShellMode::Container {
            let logs = restricted_logs.ok_or("Missing container log directory.")?;
            (
                crate::workbench::shell::container_command(cwd, command, logs, None)
                    .await
                    .map_err(|e| e.to_string())?,
                None,
            )
        } else {
            crate::workbench::shell::session_command(cwd, command, restricted_logs)
                .await
                .map_err(|e| e.to_string())?
        };
        let (code, mut text) = crate::workbench::shell::tail(process, None, 120).await?;
        if code != Some(0) {
            text.insert_str(0, &format!("exit {}\n", code.unwrap_or(-1)));
        }
        Ok((text, code))
    }

    pub async fn run_shell(&self, cwd: &Path, command: &str) -> Result<String, String> {
        self.execute_shell_raw(cwd, command, ShellMode::Native, None)
            .await
            .map(|(output, _)| output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cleanup_requires_ownership_and_readable_references_and_retains_files() {
        let temp = tempfile::tempdir().unwrap();
        let host = GeneralHost::open(temp.path()).unwrap();
        let meta = host.create_workspace_session(None).await.unwrap().meta;
        let dir = Path::new(&meta.cwd);
        let root = dir.parent().unwrap();
        fs::create_dir(root.join("other")).unwrap();
        fs::write(dir.join("keep"), b"content").unwrap();
        for id in [".", "..", "", "other", "a/b", &meta.id] {
            assert!(host.cleanup_workspace(id).is_err());
        }
        let nested = dir.join("nested");
        fs::create_dir(&nested).unwrap();
        let child = host.create_session(&nested, None).await.unwrap();
        host.delete_session(&meta.id).await.unwrap();
        host.empty_trash().unwrap();
        assert!(host.cleanup_workspace(&meta.id).is_err());
        host.delete_session(&child.meta.id).await.unwrap();
        assert!(host.cleanup_workspace(&meta.id).is_err());
        host.empty_trash().unwrap();
        let trash = host.general_dir().join("trash").join("broken");
        fs::create_dir(&trash).unwrap();
        fs::write(trash.join("session.json"), b"{").unwrap();
        assert!(host.cleanup_workspace(&meta.id).is_err());
        fs::write(
            trash.join("session.json"),
            serde_json::to_vec(&json!({"meta":meta})).unwrap(),
        )
        .unwrap();
        assert!(host.cleanup_workspace(&meta.id).is_err());
        fs::rename(trash, temp.path().join("broken")).unwrap();
        let replaced = root.join("original");
        fs::rename(dir, &replaced).unwrap();
        std::os::unix::fs::symlink(&replaced, dir).unwrap();
        assert!(host.cleanup_workspace(&meta.id).is_err());
        fs::rename(dir, root.join("link")).unwrap();
        fs::rename(replaced, dir).unwrap();
        let retired = host.cleanup_workspace(&meta.id).unwrap();
        assert_eq!(fs::read(retired.join("keep")).unwrap(), b"content");
        assert!(root.is_dir());
        assert!(!dir.exists());
    }
}
