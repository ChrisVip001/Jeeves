//! Preview and apply the same reverse changes, one agent turn at a time.
//! Files edited only by the user are never part of the plan.
use super::*;
use crate::workbench::snapshot::FileVersion;
use sha2::{Digest, Sha256};
use std::fs;

type Version = Option<FileVersion>;

#[derive(Serialize)]
struct FileDetail<'a> {
    path: &'a str,
    status: &'static str,
    conflict: bool,
    kept: bool,
    added: usize,
    deleted: usize,
    binary: bool,
}

struct Change {
    old: Version,
    new: Version,
    conflict: bool,
    kept: bool,
}

#[derive(Default)]
struct Plan(BTreeMap<String, Change>);

impl Plan {
    fn build(
        snapshots: &Snapshots,
        stored: &StoredSession,
        index: usize,
        only: Option<&[String]>,
    ) -> io::Result<Self> {
        let cwd = Path::new(&stored.meta.cwd);
        let mut plan = Plan::default();
        for turn in stored.checkpoints[index..].iter().rev() {
            let (Some(before), Some(after)) = (&turn.snapshot, &turn.after) else {
                return Err(invalid("No complete file checkpoint for this message."));
            };
            for (_, path) in snapshots.changed_files(before, after)? {
                if only.is_some_and(|paths| !paths.contains(&path)) {
                    continue;
                }
                let change = match plan.0.entry(path.clone()) {
                    std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        let old = FileVersion::read(cwd, &path)?;
                        entry.insert(Change {
                            new: old.clone(),
                            old,
                            conflict: false,
                            kept: false,
                        })
                    }
                };
                let target = snapshots.version(before, &path)?;
                if change.new == target {
                    continue;
                }
                let base = snapshots.version(after, &path)?;
                if change.new != base {
                    if let (Some(base), Some(ours), Some(theirs)) = (&base, &change.new, &target)
                        && let Some(bytes) =
                            snapshots.merge_three(Some(&base.bytes), &ours.bytes, &theirs.bytes)?
                    {
                        change.new = Some(FileVersion {
                            bytes,
                            executable: if ours.executable != base.executable {
                                ours.executable
                            } else {
                                theirs.executable
                            },
                        });
                        change.kept = true;
                        continue;
                    }
                    change.conflict = true;
                }
                change.new = target;
            }
        }
        plan.0.retain(|_, c| c.old != c.new);
        Ok(plan)
    }

    fn conflicts(&self) -> Vec<String> {
        self.0
            .iter()
            .filter(|(_, c)| c.conflict)
            .map(|(p, _)| p.clone())
            .collect()
    }

    fn fingerprint(&self, final_state: bool) -> String {
        let mut hash = Sha256::new();
        for (path, change) in &self.0 {
            hash.update(path.as_bytes());
            hash.update([0]);
            let version = if final_state {
                &change.new
            } else {
                &change.old
            };
            if let Some(file) = version {
                hash.update([1, file.executable as u8]);
                hash.update(Sha256::digest(&file.bytes));
            } else {
                hash.update([0]);
            }
        }
        format!("{:x}", hash.finalize())
    }

    fn token(&self) -> String {
        format!(
            "{}-{}-{:x}",
            self.fingerprint(false),
            self.fingerprint(true),
            Sha256::digest(
                self.0
                    .values()
                    .map(|c| c.conflict as u8)
                    .collect::<Vec<_>>()
            )
        )
    }

    fn details(&self) -> Vec<FileDetail<'_>> {
        self.0
            .iter()
            .map(|(path, c)| FileDetail {
                path,
                status: if c.old.is_none() {
                    "D"
                } else if c.new.is_none() {
                    "A"
                } else {
                    "M"
                },
                conflict: c.conflict,
                kept: c.kept && !c.conflict,
                added: 0,
                deleted: 0,
                binary: false,
            })
            .collect()
    }

    fn files(&self) -> Vec<Value> {
        self.details()
            .into_iter()
            .map(|d| {
                json!({
                    "path":d.path, "status":d.status, "conflict":d.conflict,"kept":d.kept
                })
            })
            .collect()
    }

    fn preview(&self, n: u64) -> io::Result<Value> {
        let mut details = self.details();
        let mut diff = String::new();
        let temp = tempfile::tempdir()?;
        for ((path, c), detail) in self.0.iter().zip(&mut details) {
            for (name, version) in [("before", &c.new), ("after", &c.old)] {
                fs::write(
                    temp.path().join(name),
                    version
                        .as_ref()
                        .map(|v| v.bytes.as_slice())
                        .unwrap_or_default(),
                )?;
            }
            let output = std::process::Command::new("git")
                .current_dir(temp.path())
                .args([
                    "diff",
                    "--no-index",
                    "--no-color",
                    "--no-ext-diff",
                    "--",
                    "before",
                    "after",
                ])
                .output()?;
            if !matches!(output.status.code(), Some(0 | 1)) {
                return Err(io::Error::other("could not generate rewind preview"));
            }
            let patch = String::from_utf8_lossy(&output.stdout);
            let body = patch.lines().skip_while(|line| !line.starts_with("@@"));
            detail.added = body.clone().filter(|l| l.starts_with('+')).count();
            detail.deleted = body.filter(|l| l.starts_with('-')).count();
            detail.binary = patch.contains("Binary files ");
            diff.push_str(&format!("diff --git a/{path} b/{path}\n"));
            for line in patch.lines().skip(1) {
                diff.push_str(&match line {
                    "--- a/before" => format!("--- a/{path}"),
                    "+++ b/after" => format!("+++ b/{path}"),
                    _ => line.into(),
                });
                diff.push('\n');
            }
        }
        Ok(
            json!({"n": n, "files": self.0.keys().collect::<Vec<_>>(), "details": details, "diff": diff,
                  "plan": self.token(), "off": Value::Null}),
        )
    }

    fn save(&self, slot: &mut SessionSlot) -> Result<(), String> {
        if let Err(error) = slot.save() {
            // After atomic publication a directory sync can still fail. The
            // new file is visible in that case, so retain the matching tree.
            if !slot.published() {
                let mut failed = Vec::new();
                for (path, c) in self.0.iter().rev() {
                    if FileVersion::replace(Path::new(&slot.stored.meta.cwd), path, &c.new, &c.old)
                        .is_err()
                    {
                        failed.push(path);
                    }
                }
                if !failed.is_empty() {
                    return Err(format!("{error}, check rollback of {failed:?}"));
                }
            }
            return Err(error.to_string());
        }
        Ok(())
    }

    fn apply(&self, root: &Path) -> io::Result<()> {
        let mut applied: Vec<(&String, &Change)> = vec![];
        for (path, change) in &self.0 {
            if let Err(err) = FileVersion::replace(root, path, &change.old, &change.new) {
                let mut failed = Vec::new();
                for (file, prior) in applied.into_iter().rev() {
                    if FileVersion::replace(root, file, &prior.new, &prior.old).is_err() {
                        failed.push(file);
                    }
                }
                if !failed.is_empty() {
                    return Err(io::Error::other(format!(
                        "{err}; check rollback of {failed:?}"
                    )));
                }
                return Err(err);
            }
            applied.push((path, change));
        }
        Ok(())
    }
}

impl GeneralHost {
    fn restore_plan(
        &self,
        stored: &mut StoredSession,
        index: usize,
        only: Option<&[String]>,
        force: bool,
        expected: Option<&str>,
    ) -> Result<(Plan, Writer), String> {
        let cwd = Path::new(&stored.meta.cwd);
        let snapshots = self.snapshots_for(cwd)?;
        let _workspace = snapshots.turn_guard().map_err(|e| e.to_string())?;
        let _lock = snapshots.lock().map_err(|e| e.to_string())?;
        let plan = Plan::build(&snapshots, stored, index, only).map_err(|e| e.to_string())?;
        if expected.is_some_and(|token| token != plan.token()) {
            return Err(
                "Workspace changed since preview. Nothing was restored. Review it again.".into(),
            );
        }
        let conflicts = plan.conflicts();
        if !force && !conflicts.is_empty() {
            return Err(format!(
                "These files have overlapping edits: {}. Nothing was restored. Review the conflicts before forcing a rewind.",
                conflicts.join(", ")
            ));
        }
        if !plan.0.is_empty() {
            let current = snapshots
                .commit_locked("before restore")
                .map_err(|e| e.to_string())?;
            for (path, c) in &plan.0 {
                if snapshots
                    .version(&current, path)
                    .map_err(|e| e.to_string())?
                    != c.old
                {
                    return Err(format!(
                        "Cannot make a reliable backup of {path}. Nothing was restored."
                    ));
                }
            }
            plan.apply(cwd).map_err(|e| e.to_string())?;
            stored.undo_after = Some(current);
            stored.undo_paths = plan.0.keys().cloned().collect();
            stored.undo_expected = Some(plan.fingerprint(true));
        }
        Ok((plan, _workspace))
    }

    pub async fn rewind_preview(&self, id: &str, n: Option<u64>) -> Result<Value, String> {
        let slot = self.slot(id).await?;
        let guard = slot.lock().await;
        let stored = &guard.stored;
        let index = stored
            .checkpoints
            .iter()
            .rposition(|cp| n.is_none_or(|n| n == cp.n))
            .ok_or("There is no such message to go back to.")?;
        let n = stored.checkpoints[index].n;
        if stored.checkpoints[index..]
            .iter()
            .any(|cp| cp.snapshot.is_none() || cp.after.is_none())
        {
            return Ok(
                json!({"n": n, "files": [], "details": [], "diff": "", "off":"No complete file checkpoint for this message."}),
            );
        }
        let snapshots = self.snapshots_for(Path::new(&stored.meta.cwd))?;
        let _workspace = snapshots.turn_guard().map_err(|e| e.to_string())?;
        let _lock = snapshots.lock().map_err(|e| e.to_string())?;
        Plan::build(&snapshots, stored, index, None)
            .and_then(|p| p.preview(n))
            .map_err(|e| e.to_string())
    }

    pub async fn put_back_session(&self, id: &str) -> Result<String, String> {
        self.put_back_files(id)
            .await
            .map(|_| "Put the last overwritten changes back.".into())
    }

    pub async fn put_back_files(&self, id: &str) -> Result<Vec<String>, String> {
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        if guard.stored.decision.is_some() {
            return Err("Resolve the pending decision first.".into());
        }
        let stored = &mut guard.stored;
        let after = stored
            .undo_after
            .as_ref()
            .ok_or("There are no overwritten changes to put back.")?;
        let root = Path::new(&stored.meta.cwd);
        let snapshots = self.snapshots_for(root)?;
        let _workspace = snapshots.turn_guard().map_err(|e| e.to_string())?;
        let _lock = snapshots.lock().map_err(|e| e.to_string())?;
        let mut plan = Plan::default();
        for path in &stored.undo_paths {
            plan.0.insert(
                path.clone(),
                Change {
                    old: FileVersion::read(root, path).map_err(|e| e.to_string())?,
                    new: snapshots.version(after, path).map_err(|e| e.to_string())?,
                    conflict: false,
                    kept: false,
                },
            );
        }
        if plan.0.is_empty() || stored.undo_expected.as_ref() != Some(&plan.fingerprint(false)) {
            return Err("Cannot safely put back these files. The workspace changed or the original check is unavailable.".into());
        }
        plan.apply(root).map_err(|e| e.to_string())?;
        stored.undo_after = None;
        stored.undo_expected = None;
        let paths = std::mem::take(&mut stored.undo_paths);
        plan.save(&mut guard)?;
        Ok(paths)
    }
    pub async fn undo_session(&self, id: &str) -> Result<String, String> {
        self.undo_with(id, false).await
    }

    pub async fn undo_with(&self, id: &str, force: bool) -> Result<String, String> {
        self.undo_files(id, force, None)
            .await
            .map(|(message, _, _)| message)
    }

    pub async fn undo_files(
        &self,
        id: &str,
        force: bool,
        expected: Option<&str>,
    ) -> Result<(String, Vec<Value>, Vec<String>), String> {
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        if guard.stored.decision.is_some() {
            return Err("Resolve the pending decision first.".into());
        }
        if self.is_busy(id) {
            return Err("Wait until the model is done before undoing.".to_owned());
        }
        let index = guard
            .stored
            .checkpoints
            .len()
            .checked_sub(1)
            .ok_or("Nothing to undo for this message.")?;
        let (plan, _workspace) =
            self.restore_plan(&mut guard.stored, index, None, force, expected)?;
        let restored = &plan.0;
        let overwritten = plan.conflicts();
        guard.stored.last_after = None;
        guard.stored.meta.updated_at = now_ms();
        plan.save(&mut guard)?;
        let mut message = if restored.is_empty() {
            "No workspace files needed restoring.".to_owned()
        } else {
            format!(
                "Restored {} file(s) to before the last message.",
                restored.len()
            )
        };
        if !overwritten.is_empty() {
            message.push_str(&format!(
                " Overwrote newer changes to: {} (put-back restores them).",
                overwritten.join(", ")
            ));
        }
        Ok((message, plan.files(), overwritten))
    }

    pub async fn revert_files(&self, id: &str, paths: &[String]) -> Result<Value, String> {
        if paths.is_empty() {
            return Err("Choose the files to put back.".to_owned());
        }
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        if guard.stored.decision.is_some() {
            return Err("Resolve the pending decision first.".into());
        }
        let index = guard
            .stored
            .checkpoints
            .len()
            .checked_sub(1)
            .ok_or("There is no checkpoint to put these files back to.")?;
        let label = guard.stored.checkpoints[index].user_text.clone();
        let (plan, _workspace) =
            self.restore_plan(&mut guard.stored, index, Some(paths), false, None)?;
        let restored: Vec<_> = plan.0.keys().collect();
        plan.save(&mut guard)?;
        Ok(json!({"files": restored, "label": label}))
    }

    /// Rewind to before message *n*: the conversation, the files, or both.
    pub async fn rewind_to(
        &self,
        id: &str,
        n: Option<u64>,
        what: &str,
        force: bool,
    ) -> Result<Value, String> {
        self.rewind_checked(id, n, what, force, None).await
    }

    pub async fn rewind_checked(
        &self,
        id: &str,
        n: Option<u64>,
        what: &str,
        force: bool,
        expected: Option<&str>,
    ) -> Result<Value, String> {
        if !matches!(what, "conversation" | "code" | "both") {
            return Err("what must be conversation, code or both".to_owned());
        }
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        if guard.stored.decision.is_some() {
            return Err("Resolve the pending decision first.".into());
        }
        if self.is_busy(id) {
            return Err("Wait until the model is done before rewinding.".to_owned());
        }
        let index = match n {
            Some(n) => guard
                .stored
                .checkpoints
                .iter()
                .position(|checkpoint| checkpoint.n == n)
                .ok_or("There is no such message to go back to.")?,
            None => guard
                .stored
                .checkpoints
                .len()
                .checked_sub(1)
                .ok_or("There is no such message to go back to.")?,
        };
        let checkpoint = guard.stored.checkpoint_at(index)?;
        let code = what == "code" || what == "both";
        let conversation = what == "conversation" || what == "both";
        let mut changed = Vec::new();
        let mut overwritten = Vec::new();
        let mut restore = None;
        if code {
            let (plan, workspace) =
                self.restore_plan(&mut guard.stored, index, None, force, expected)?;
            changed = plan.files();
            overwritten = plan.conflicts();
            restore = Some((plan, workspace));
            guard.stored.last_before = None;
            guard.stored.last_after = None;
        }
        guard.stored.suggestion = None;
        if conversation {
            guard.stored.prompt = checkpoint.prompt.clone();
            guard.stored.prompt_images = checkpoint.prompt_images.clone();
            guard.stored.state = checkpoint.state.clone();
            guard.stored.transcript.truncate(checkpoint.transcript_len);
            guard.stored.checkpoints.truncate(index);
            guard.stored.next_turn = checkpoint.n;
            guard.stored.last_before = None;
            guard.stored.last_after = None;
        }
        guard.stored.meta.updated_at = now_ms();
        if let Some((plan, _)) = &restore {
            plan.save(&mut guard)?;
        } else {
            guard.save().map_err(|error| error.to_string())?;
        }
        self.inner
            .store
            .upsert(&guard.stored.meta)
            .map_err(|error| error.to_string())?;
        Ok(json!({
            "text": if conversation { checkpoint.user_text.clone() } else { String::new() },
            "conversation": conversation,
            "code": code,
            "files": changed,
            "overwritten": overwritten,
            "n": checkpoint.n,
            "state": guard.stored.view(),
        }))
    }
}

impl GeneralHost {
    /// Diff for the TUI: the last message, every recorded turn (`all`), or
    /// one workspace path.
    pub async fn diff_range(
        &self,
        id: &str,
        all: bool,
        path: Option<&str>,
    ) -> Result<String, String> {
        if let Some(path) = path {
            let relative = Path::new(path);
            if path.trim().is_empty()
                || relative.is_absolute()
                || path
                    .split(['/', '\\'])
                    .any(|part| part == ".." || part == ".git")
            {
                return Err("Use a relative workspace file path.".to_owned());
            }
        }
        let slot = self.slot(id).await?;
        let guard = slot.lock().await;
        let Some(last) = guard.stored.checkpoints.last() else {
            return Ok(String::new());
        };
        let cwd = PathBuf::from(&guard.stored.meta.cwd);
        let snapshots = self.snapshots_for(&cwd)?;
        let before = if all {
            guard
                .stored
                .checkpoints
                .first()
                .and_then(|checkpoint| checkpoint.snapshot.clone())
        } else {
            last.snapshot.clone()
        };
        let after = last
            .after
            .clone()
            .or_else(|| guard.stored.last_after.clone());
        let (Some(before), Some(after)) = (before, after) else {
            return Ok(String::new());
        };
        match path {
            Some(path) => snapshots.diff_path(&before, &after, path),
            None => snapshots.diff(&before, &after),
        }
        .map_err(|error| error.to_string())
    }

    pub async fn diff_session(&self, id: &str) -> Result<String, String> {
        let slot = self.slot(id).await?;
        let guard = slot.lock().await;
        let (Some(before), Some(after)) = (&guard.stored.last_before, &guard.stored.last_after)
        else {
            return Ok("No changes recorded for this message yet.".to_owned());
        };
        let cwd = PathBuf::from(&guard.stored.meta.cwd);
        let snapshots = Snapshots::open(&self.inner.general_dir.join("snapshots"), &cwd)
            .map_err(|error| error.to_string())?;
        snapshots
            .diff(before, after)
            .map_err(|error| error.to_string())
    }

    pub(super) fn snapshots_for(&self, cwd: &Path) -> Result<Snapshots, String> {
        Snapshots::open(&self.inner.general_dir.join("snapshots"), cwd)
            .map_err(|error| error.to_string())
    }

    /// Rewind the latest user message: restore kernel state, transcript and
    /// workspace snapshot recorded before that message.
    pub async fn rewind_session(&self, id: &str) -> Result<GeneralSessionView, String> {
        self.rewind_to(id, None, "both", false).await?;
        self.session(id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn preview_and_rewind_match_across_turns_and_detect_drift() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("work");
        fs::create_dir(&cwd).unwrap();
        let host = GeneralHost::open(dir.path().join("home")).unwrap();
        let id = host.create_session(&cwd, None).await.unwrap().meta.id;
        let snapshots = host.snapshots_for(&cwd).unwrap();
        let special = "g\t文\n.txt ";
        fs::write(cwd.join("old"), "one").unwrap();
        let before = snapshots.commit("a").unwrap();
        fs::rename(cwd.join("old"), cwd.join(special)).unwrap();
        let after = snapshots.commit("b").unwrap();
        fs::write(cwd.join("user-only"), "keep").unwrap();
        let before2 = snapshots.commit("c").unwrap();
        fs::write(cwd.join("other"), "two").unwrap();
        let after2 = snapshots.commit("d").unwrap();
        let slot = host.slot(&id).await.unwrap();
        slot.lock().await.stored.checkpoints = vec![
            TurnCheckpoint {
                snapshot: Some(before),
                after: Some(after),
                ..Default::default()
            },
            TurnCheckpoint {
                n: 1,
                snapshot: Some(before2),
                after: Some(after2),
                ..Default::default()
            },
        ];
        let preview = host.rewind_preview(&id, Some(0)).await.unwrap();
        assert_eq!(preview["files"], json!([special, "old", "other"]));
        fs::write(cwd.join("other"), "new user edit").unwrap();
        assert!(
            host.rewind_checked(&id, Some(0), "both", true, preview["plan"].as_str())
                .await
                .is_err()
        );
        assert!(cwd.join(special).is_file());
        let fresh = host.rewind_preview(&id, Some(0)).await.unwrap();
        assert_eq!(fresh["details"][2]["conflict"], true);
        let result = host
            .rewind_checked(&id, Some(0), "both", true, fresh["plan"].as_str())
            .await
            .unwrap();
        assert_eq!(result["files"].as_array().unwrap().len(), 3);
        assert_eq!(fs::read(cwd.join("user-only")).unwrap(), b"keep");
        assert_eq!(fs::read(cwd.join("old")).unwrap(), b"one");
        assert!(!cwd.join("other").exists());
        fs::write(cwd.join("old"), "manual edit").unwrap();
        assert!(host.put_back_session(&id).await.is_err());
        assert_eq!(fs::read(cwd.join("old")).unwrap(), b"manual edit");
    }

    #[tokio::test]
    async fn failed_session_publication_restores_the_files() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("work");
        fs::create_dir(&work).unwrap();
        let host = GeneralHost::open(tmp.path().join("home")).unwrap();
        let id = host.create_session(&work, None).await.unwrap().meta.id;
        let slot = host.slot(&id).await.unwrap();
        let mut guard = slot.lock().await;
        let path = work.join("keep");
        fs::write(&path, "data").unwrap();
        let mut plan = Plan::default();
        plan.0.insert(
            "keep".into(),
            Change {
                old: FileVersion::read(&work, "keep").unwrap(),
                new: None,
                conflict: false,
                kept: false,
            },
        );
        plan.apply(&work).unwrap();
        fs::write(&guard.path, "externally altered").unwrap();
        assert!(plan.save(&mut guard).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "data");
        assert_eq!(
            fs::read_to_string(&guard.path).unwrap(),
            "externally altered"
        );
    }

    #[test]
    fn stale_second_path_rolls_back_first_and_git_failure_is_not_absence() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("work");
        fs::create_dir(&cwd).unwrap();
        let snapshots = Snapshots::open(&dir.path().join("data"), &cwd).unwrap();
        let mut plan = Plan::default();
        for name in ["a", "b"] {
            fs::write(cwd.join(name), "before").unwrap();
            plan.0.insert(
                name.into(),
                Change {
                    old: FileVersion::read(&cwd, name).unwrap(),
                    new: None,
                    conflict: false,
                    kept: false,
                },
            );
        }
        fs::write(cwd.join("b"), "drift").unwrap();
        assert!(plan.apply(&cwd).is_err());
        assert_eq!(fs::read(cwd.join("a")).unwrap(), b"before");
        assert_eq!(fs::read(cwd.join("b")).unwrap(), b"drift");
        assert!(snapshots.version(&"0".repeat(40), "a").is_err());
    }
}
