//! The host owns the decision. Only a matching owner response can release a
//! complete, unstarted kernel group. Neither model output nor a hook can grant it.
use super::*;
use jeeves_kernel::{Call, Observation};
use sha2::{Digest, Sha256};
use std::os::unix::fs::MetadataExt;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Clarify,
    Review,
    Approval,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Question {
    kind: Kind,
    prompt: String,
    #[serde(default)]
    options: Vec<String>,
}

pub(super) fn question(args: &Value) -> Option<Question> {
    if args.as_object()?.len() != 1 {
        return None;
    }
    let q: Question = serde_json::from_value(args.get("decision")?.clone()).ok()?;
    (q.kind != Kind::Approval
        && !q.prompt.trim().is_empty()
        && q.prompt.len() <= 16384
        && q.options.len() <= 8
        && q.options
            .iter()
            .all(|s| !s.trim().is_empty() && s.len() <= 512)
        && (q.kind != Kind::Review || q.options.is_empty()))
    .then_some(q)
}

// Risk prompts are a convenience, not a shell sandbox. Scripts can conceal
// arbitrary effects. Confirm-all does not attempt to interpret shell syntax.
fn sensitive(command: &str) -> bool {
    // Scan all command segments, including paths, chains, substitutions and
    // simple quoted wrappers. Unknown programs are covered by confirm_all.
    const EFFECTS: &[&str] = &[
        "rm",
        "rmdir",
        "unlink",
        "shred",
        "trash",
        "-delete",
        "truncate",
        "drop",
        "sudo",
        "doas",
        "su",
        "chown",
        "chmod",
        "dd",
        "mkfs",
        "diskutil",
        "shutdown",
        "reboot",
        "ssh",
        "scp",
        "rsync",
        "sftp",
        "sendmail",
        "mail",
        "mailx",
        "osascript",
        "deploy",
        "publish",
        "destroy",
        "push",
        "--force",
        "--hard",
        "eval",
        "curl",
        "wget",
        "gh",
        "kubectl",
        "terraform",
        "aws",
        "gcloud",
        "az",
        "docker",
        "mcp",
    ];
    const GIT_CHANGES: &[&str] = &[
        "reset", "clean", "restore", "checkout", "rebase", "revert", "merge", "-d",
    ];
    const SCRIPT_EFFECTS: &[&str] = &[
        "shutil.rmtree(",
        ".unlink(",
        "os.remove(",
        "os.system(",
        "subprocess.",
        "requests.post(",
        "send_mail(",
        "smtplib.",
        "fs.rm",
        ">/etc/",
        "> /etc/",
    ];
    let plain = command.replace(['\\', '\'', '"'], "").to_ascii_lowercase();
    let mut words = plain.split(|c: char| c.is_whitespace() || ";|&()<>/$`".contains(c));
    words.clone().any(|x| EFFECTS.contains(&x))
        || (words.clone().any(|x| x == "git") && words.any(|x| GIT_CHANGES.contains(&x)))
        || SCRIPT_EFFECTS.iter().any(|sig| plain.contains(sig))
}

pub(super) fn needs_decision(calls: &[Call], all: bool) -> bool {
    all || calls.iter().any(|call| {
        let a = &call.arguments;
        a.get("decision").is_some()
            || a["confirm"] == true
            || a["command"].as_str().is_some_and(sensitive)
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Decision {
    pub id: String,
    pub kind: Kind,
    pub prompt: String,
    pub options: Vec<String>,
    pub commands: Vec<Value>,
    pub created_at: u64,
    pub revision: Option<String>,
    nonce: u64,
    binding: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Approve,
    Answer,
    Accept,
    Revise,
    Decline,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionReply {
    pub id: String,
    pub action: Action,
    #[serde(default)]
    pub text: String,
}

impl DecisionReply {
    pub fn declined(&self) -> bool {
        self.action == Action::Decline
    }
    pub(super) fn display(&self) -> String {
        let verb = match self.action {
            Action::Approve => "Approved once",
            Action::Answer => "Answer",
            Action::Accept => "Accepted",
            Action::Revise => "Changes requested",
            Action::Decline => "Declined",
        };
        if self.text.trim().is_empty() {
            verb.into()
        } else {
            format!("{verb} · {}", self.text.trim())
        }
    }
}

fn digest(v: Value) -> String {
    format!("{:x}", Sha256::digest(v.to_string()))
}

impl StoredSession {
    fn held(&self) -> Result<&[Call], String> {
        self.state
            .as_ref()
            .and_then(AgentState::pending)
            .ok_or_else(|| "Missing held calls.".into())
    }

    fn binding(&self, hooks: &hooks::Hooks) -> Result<String, String> {
        let m = &self.meta;
        let dir = std::fs::metadata(&m.cwd).map_err(|e| e.to_string())?;
        Ok(digest(json!([
            m.id,
            m.cwd,
            dir.dev(),
            dir.ino(),
            m.shell,
            self.held()?,
            self.config,
            hooks
        ])))
    }

    pub(super) fn request_decision(&mut self, hooks: &hooks::Hooks) -> Result<(), String> {
        let calls = self.held()?;
        let question = question(&calls[0].arguments);
        let commands = if question.is_none() {
            calls.iter().map(|c| c.arguments.clone()).collect()
        } else {
            Vec::new()
        };
        let Question {
            kind,
            prompt,
            options,
        } = question.unwrap_or(Question {
            kind: Kind::Approval,
            prompt: "Allow this command group once?".into(),
            options: vec![],
        });
        let binding = self.binding(hooks)?;
        let created_at = now_ms();
        let revision = self.last_after.clone();
        let nonce = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let id = digest(json!([
            binding, revision, kind, prompt, options, commands, created_at, nonce
        ]));
        self.meta.decision_id = Some(id.clone());
        self.decision = Some(Decision {
            id,
            kind,
            prompt,
            options,
            commands,
            created_at,
            revision,
            nonce,
            binding,
        });
        Ok(())
    }

    pub(super) fn check_decision(&self, reply: &DecisionReply) -> Result<&Decision, String> {
        let d = self
            .decision
            .as_ref()
            .filter(|d| d.id == reply.id && self.meta.decision_id.as_ref() == Some(&d.id))
            .ok_or("This decision is no longer pending.")?;
        let has_text = !reply.text.trim().is_empty();
        if reply.text.len() > 16384
            || reply.text.contains('\0')
            || !match reply.action {
                Action::Decline => true,
                Action::Approve => d.kind == Kind::Approval && !has_text,
                Action::Answer => d.kind == Kind::Clarify && has_text,
                Action::Accept => d.kind == Kind::Review && !has_text,
                Action::Revise => d.kind != Kind::Clarify && has_text,
            }
        {
            return Err("Invalid response for this decision.".into());
        }
        Ok(d)
    }

    pub(super) fn validate_release(
        &self,
        reply: &DecisionReply,
        hooks: &hooks::Hooks,
        snapshots: Option<&Snapshots>,
    ) -> Result<(), String> {
        let d = self.check_decision(reply)?;
        if d.binding != self.binding(hooks)?
            || d.revision != self.last_after
            || d.id
                != digest(json!([
                    d.binding,
                    d.revision,
                    d.kind,
                    d.prompt,
                    d.options,
                    d.commands,
                    d.created_at,
                    d.nonce
                ]))
        {
            return Err("The request or execution scope changed. Decline and start again.".into());
        }
        if matches!(reply.action, Action::Approve | Action::Accept) {
            let fresh = match (snapshots, d.revision.as_deref()) {
                (Some(s), Some(v)) => s.matches(v).map_err(|e| e.to_string())?,
                _ => false,
            };
            if !fresh {
                return Err(
                    "Workspace changed or snapshot unavailable. Decline or request a revision."
                        .into(),
                );
            }
        }
        if reply.action == Action::Approve
            && !self
                .held()?
                .iter()
                .map(|c| &c.arguments)
                .eq(d.commands.iter())
        {
            return Err("Approval does not match the commands.".into());
        }
        Ok(())
    }

    pub(super) fn settle_without_execution(&mut self, reply: &DecisionReply) -> Result<(), String> {
        let results = self
            .held()?
            .iter()
            .map(|c| Observation {
                id: c.id.clone(),
                output: format!("No shell execution. User decision · {}", reply.display()),
            })
            .collect();
        self.state
            .as_mut()
            .ok_or("Missing decision state.")?
            .resolve::<()>(results)
            .map_err(|_| "Decision receipts do not match.".to_owned())
    }

    pub(super) fn record_decision(&mut self, reply: &DecisionReply) -> Result<(), String> {
        let d = self.decision.take().ok_or("Missing held decision.")?;
        self.meta.decision_id = None;
        let subject = if d.kind == Kind::Approval {
            d.commands
                .iter()
                .map(|c| c["command"].as_str().unwrap_or_default())
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            d.prompt
        };
        self.transcript.push(TranscriptEntry::Decision {
            request_id: d.id,
            action: reply.action,
            subject,
            text: reply.display(),
        });
        Ok(())
    }
}

impl GeneralHost {
    pub async fn set_confirm_all(&self, id: &str, enabled: bool) -> Result<(), String> {
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        guard.ensure_settled()?;
        let old = guard.stored.confirm_all;
        guard.stored.confirm_all = enabled;
        guard.save().map_err(|e| e.to_string())?;
        if let Err(e) = self.save_setting("confirm_all", Some(&Value::Bool(enabled))) {
            guard.stored.confirm_all = old;
            guard.save().map_err(|e| e.to_string())?;
            return Err(e);
        }
        Ok(())
    }

    pub(crate) async fn check_decision_reply(
        &self,
        id: &str,
        r: &DecisionReply,
    ) -> Result<u64, String> {
        let slot = self.slot(id).await?;
        let guard = slot.lock().await;
        guard.check_reply(r)?;
        Ok(guard.stored.next_turn)
    }

    pub async fn pending_decisions(&self) -> Result<Vec<Value>, String> {
        let mut items = Vec::new();
        for m in self
            .list_sessions()
            .await?
            .into_iter()
            .filter(|m| m.decision_id.is_some())
        {
            let (_, _, extras) = self.session_snapshot(&m.id).await?;
            if !extras["decision"].is_null() {
                items.push(json!({"session":m.id,"title":m.title,"cwd":m.cwd,"decision":extras["decision"]}));
            }
        }
        Ok(items)
    }

    // Declining must work offline, even after the directory has disappeared.
    pub async fn decline_decision(&self, id: &str, reply: &DecisionReply) -> Result<(), String> {
        if !reply.declined() {
            return Err("Expected decline.".into());
        }
        let _claim = self.claim_turn(id)?;
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        guard.check_reply(reply)?;
        guard.stored.settle_without_execution(reply)?;
        guard.stored.record_decision(reply)?;
        if let Some(e) = guard
            .stored
            .checkpoints
            .last_mut()
            .and_then(|c| c.evidence.as_mut())
        {
            e.response = "declined".into();
        }
        guard.stored.meta.updated_at = now_ms();
        self.save_session(&mut guard)
    }
}

impl SessionSlot {
    pub(super) fn check_reply(&self, reply: &DecisionReply) -> Result<(), String> {
        if !self.interrupted()?.is_empty() {
            return Err(recovery::REVIEW.into());
        }
        self.stored.check_decision(reply)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jeeves_kernel::Status;

    fn call(arguments: Value) -> Call {
        Call {
            id: "call1".into(),
            name: "bash".into(),
            arguments,
        }
    }

    #[test]
    fn request_shape_is_exclusive_and_never_a_grant() {
        for bad in [
            json!({"decision":{"kind":"approval","prompt":"grant?"}}),
            json!({"decision":{"kind":"clarify","prompt":" "}}),
            json!({"decision":{"kind":"review","prompt":"yes","options":["allow"]}}),
            json!({"decision":{"kind":"clarify","prompt":"yes","options":[""]}}),
            json!({"decision":{"kind":"review","prompt":"ok"},"command":"touch wrong"}),
            json!({"decision":{"kind":"review","prompt":"yes","approved":true}}),
        ] {
            assert!(question(&bad).is_none());
        }
        let a = json!({"decision":{"kind":"clarify","prompt":"Pick","options":["A","B"]}});
        assert!(question(&a).is_some());
        assert!(needs_decision(&[call(a)], false));
    }

    #[test]
    fn risk_is_checked_across_the_group_even_if_confirm_is_false() {
        for cmd in [
            "echo go && /bin/rm -f file",
            "git -C x push origin main",
            "sudo id",
            "npm run deploy",
            "find . -delete",
            "curl -X POST https://example.invalid",
            "python -c 'import os; os.remove(1)'",
            "jeeves mcp call x y '{}'",
        ] {
            assert!(
                needs_decision(
                    &[
                        call(json!({"command":"pwd"})),
                        call(json!({"command":cmd,"confirm":false}))
                    ],
                    false
                ),
                "{cmd}"
            );
        }
        let batch = [call(json!({"command":"git status --short"}))];
        assert!(!needs_decision(&batch, false));
        assert!(needs_decision(&batch, true));
        assert!(needs_decision(
            &[call(json!({"command":"pwd","confirm":true}))],
            false
        ));
    }

    #[test]
    fn held_request_survives_reload_and_cannot_authorize_changed_calls() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = StoredSession::default();
        s.meta.id = "test".into();
        s.meta.cwd = dir.path().display().to_string();
        s.state = Some(
            serde_json::from_value(json!({
                "history":[],"usage":[],"phase":{"Waiting":Reply{
                    state:Value::Null,text:String::new(),usage:Default::default(),
                    calls:vec![call(json!({"command":"true","confirm":true}))]
                }}
            }))
            .unwrap(),
        );
        let hooks = hooks::Hooks::default();
        s.request_decision(&hooks).unwrap();
        let mut s: StoredSession =
            serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
        let mut reply = DecisionReply {
            id: s.meta.decision_id.clone().unwrap(),
            action: Action::Approve,
            text: String::new(),
        };
        assert!(s.validate_release(&reply, &hooks, None).is_err());
        let cp = s.checkpoint(None, "approve");
        assert!(cp.state.unwrap().pending().is_none());
        reply.action = Action::Revise;
        reply.text = "do less".into();
        assert!(s.validate_release(&reply, &hooks, None).is_ok());
        s.decision.as_mut().unwrap().commands[0]["command"] = json!("changed");
        assert!(s.validate_release(&reply, &hooks, None).is_err());
        assert_eq!(s.state.as_ref().unwrap().status(), Status::Waiting);
        reply.action = Action::Decline;
        s.settle_without_execution(&reply).unwrap();
        s.record_decision(&reply).unwrap();
        assert!(s.check_decision(&reply).is_err());
        let state = s.state.unwrap();
        assert!(state.valid_history());
        assert_eq!(state.status(), Status::Ready);
        assert_eq!(state.history()[0].observations[0].id, "call1");
    }
}
