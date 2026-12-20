//! A final response, command receipts and a human-selected check are different facts.
//! Only a user-requested check can establish a result for a captured revision.
use super::*;

impl TurnCheckpoint {
    // Rewind may reuse the turn number. A result belongs to both the turn and the file revision.
    pub(super) fn revision(&self) -> Option<String> {
        self.after
            .as_ref()
            .map(|after| format!("{}:{after}", self.n))
    }
}

impl GeneralHost {
    pub async fn changes(&self, id: &str) -> Result<Value, String> {
        self.review(id, true).await
    }

    /// CLI summaries do not need the contents of every changed file.
    pub async fn evidence(&self, id: &str) -> Result<Value, String> {
        let mut result = self.review(id, false).await?;
        if let Some(map) = result.as_object_mut() {
            map.remove("patch");
        }
        Ok(result)
    }

    async fn review(&self, id: &str, include_patch: bool) -> Result<Value, String> {
        let slot = self.slot(id).await?;
        let guard = slot.lock().await;
        let (interrupted, outcomes) = guard.interrupted_work()?;
        if !interrupted.is_empty() {
            return Ok(
                json!({"files": [], "patch": "", "label": "", "can_undo": false,
                "off": "Interrupted shell work needs review.",
                "evidence": ExecutionEvidence::for_turn(&outcomes, "interrupted", None)}),
            );
        }
        let Some(cp) = guard.stored.checkpoints.last() else {
            return Ok(json!({"files": [], "patch": "", "label": ""}));
        };
        let mut evidence = cp.evidence.clone();
        let change = || -> Result<_, String> {
            let before = cp.snapshot.as_deref().ok_or("Missing initial snapshot.")?;
            let after = cp
                .after
                .as_ref()
                .or(guard.stored.last_after.as_ref())
                .ok_or("Missing final snapshot.")?;
            let snapshots = self.snapshots_for(Path::new(&guard.stored.meta.cwd))?;
            let files = snapshots
                .changed_files(before, after)
                .map_err(|e| e.to_string())?;
            let patch = if include_patch && !files.is_empty() {
                snapshots
                    .review_diff(before, after)
                    .map_err(|e| e.to_string())?
            } else {
                String::new()
            };
            Ok((snapshots, after, files, patch))
        };
        let (snapshots, after, files, patch) = match change() {
            Ok(change) => change,
            Err(error) => {
                if let Some(e) = &mut evidence {
                    e.files_changed = None;
                    e.verification = Verification::Unknown;
                }
                return Ok(json!({"files": [], "patch": "", "label": cp.user_text,
                    "n": cp.n, "can_undo": false, "off": error, "evidence": evidence}));
            }
        };
        if let Some(e) = &mut evidence
            && e.check.is_some()
        {
            e.verification = match snapshots.matches(after) {
                Ok(true) => e.verification.clone(),
                Ok(false) => Verification::Stale,
                Err(_) => Verification::Unknown,
            };
        }
        let files: Vec<_> = files
            .into_iter()
            .map(|(status, path)| json!({"status": status, "path": path}))
            .collect();
        Ok(json!({
            "files": files, "patch": patch, "label": cp.user_text, "evidence": evidence,
            "n": cp.n, "revision": cp.revision(), "can_undo": guard.stored.last_after.is_some(),
        }))
    }

    /// Pin the current turn without loading a diff or refreshing an old check.
    /// The command still validates the revision while holding both locks.
    pub async fn verify_latest(&self, id: &str, command: &str) -> Result<Value, String> {
        let slot = self.slot(id).await?;
        let revision = slot
            .lock()
            .await
            .stored
            .checkpoints
            .last()
            .and_then(TurnCheckpoint::revision)
            .ok_or("No checkable turn.")?;
        self.verify(id, &revision, command).await
    }

    /// The same ownership and shell path as a person's explicit !command.
    /// A stale browser tab must not run a check on a different turn.
    pub async fn verify(&self, id: &str, revision: &str, command: &str) -> Result<Value, String> {
        self.manual_command(id, command, false, Some(revision))
            .await
    }
}
