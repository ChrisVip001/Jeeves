//! A final response, command receipts and a human-selected check are different facts.
//! Only a user-requested check can establish a result for a captured revision.
use super::*;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Verification {
    #[default]
    NotRun,
    Passed,
    Failed,
    Stale,
    Unknown,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ExecutionEvidence {
    pub response: String,
    pub commands: usize,
    pub failed: usize,
    pub unconfirmed: usize,
    pub files_changed: Option<usize>,
    pub verification: Verification,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
}

impl ExecutionEvidence {
    pub(super) fn from_entries(
        entries: &[TranscriptEntry],
        response: &str,
        files_changed: Option<usize>,
    ) -> Self {
        let mut evidence = Self {
            response: response.into(),
            files_changed,
            ..Self::default()
        };
        for entry in entries {
            if let TranscriptEntry::Tool { status, .. } = entry {
                evidence.commands += 1;
                match status.as_str() {
                    "exit 0" | "observed" => {}
                    "unconfirmed" | "failed (unconfirmed)" => evidence.unconfirmed += 1,
                    _ => evidence.failed += 1,
                }
            }
        }
        if evidence.unconfirmed > 0 || response == "interrupted" {
            evidence.verification = Verification::Unknown;
        }
        evidence
    }
}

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
        let interrupted = guard.interrupted()?;
        if !interrupted.is_empty() {
            return Ok(
                json!({"files": [], "patch": "", "label": "", "can_undo": false,
                "off": "Interrupted shell work needs review.",
                "evidence": ExecutionEvidence::from_entries(&interrupted, "interrupted", None)}),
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

    /// The same ownership and shell path as a person's explicit !command.
    /// A stale browser tab must not run a check on a different turn.
    pub async fn verify(&self, id: &str, revision: &str, command: &str) -> Result<Value, String> {
        self.manual_command(id, command, false, Some(revision))
            .await
    }
}
