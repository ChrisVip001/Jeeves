//! A final response, command receipts and changed files are different facts.
use super::*;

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
        let (_, _, files, patch) = match change() {
            Ok(change) => change,
            Err(error) => {
                if let Some(e) = &mut evidence {
                    e.files_changed = None;
                }
                return Ok(json!({"files": [], "patch": "", "label": cp.user_text,
                    "n": cp.n, "can_undo": false, "off": error, "evidence": evidence}));
            }
        };
        let files: Vec<_> = files
            .into_iter()
            .map(|(status, path)| json!({"status": status, "path": path}))
            .collect();
        Ok(json!({
            "files": files, "patch": patch, "label": cp.user_text, "evidence": evidence,
            "n": cp.n, "can_undo": guard.stored.last_after.is_some(),
        }))
    }
}
