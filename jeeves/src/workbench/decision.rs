//! The host owns the decision. Only a matching owner response can release a
//! complete, unstarted kernel group. Neither model output nor a hook can grant it.
use super::*;
use jeeves_kernel::{Call, Observation};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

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

/// The host's thin default policy: ordinary, reversible local work runs
/// automatically; only a small closed set of critical actions pauses once.
#[derive(Clone, Debug)]
pub(super) struct Ask {
    pub origin: &'static str,
    pub kind: Option<super::guard::CriticalKind>,
    pub target: String,
    pub prompt: String,
    pub session_allow: bool,
    pub memo: Option<String>,
}

fn approval_prompt(kind: super::guard::CriticalKind, target: &str) -> String {
    use super::guard::CriticalKind;
    match kind {
        CriticalKind::ExternalIrreversible => format!("Allow this external action: {target}"),
        CriticalKind::OutsideBoundary => {
            format!("Allow an action outside the workspace: {target}")
        }
        CriticalKind::SecretEgress => {
            format!("Allow a network action that may send secrets: {target}")
        }
        CriticalKind::OpaqueDynamic => {
            format!("Allow a dynamic script that cannot be classified: {target}")
        }
    }
}

pub(super) fn approval_ask(
    calls: &[Call],
    confirm_all: bool,
    cwd: &Path,
    approved: &BTreeSet<String>,
    allow_rules: &[String],
) -> Option<Ask> {
    if confirm_all {
        return Some(Ask {
            origin: "confirm_all",
            kind: None,
            target: String::new(),
            prompt: "Allow this command group? Every-group confirmation is on.".to_owned(),
            session_allow: false,
            memo: None,
        });
    }
    for call in calls {
        let Some(command) = call.arguments["command"].as_str() else {
            continue;
        };
        let Some(risk) = super::guard::assess(command, cwd) else {
            continue;
        };
        if risk.kind != super::guard::CriticalKind::OpaqueDynamic
            && super::guard::allowed(command, allow_rules)
        {
            continue;
        }
        let key = risk
            .memo
            .as_ref()
            .map(|memo| format!("{}:{memo}", risk.kind.as_str()));
        if key.as_ref().is_some_and(|key| approved.contains(key)) {
            continue;
        }
        return Some(Ask {
            origin: "critical",
            kind: Some(risk.kind),
            prompt: approval_prompt(risk.kind, &risk.target),
            target: risk.target,
            session_allow: risk.memo.is_some(),
            memo: risk.memo,
        });
    }
    None
}

pub(super) fn blocked_command(
    command: &str,
    deny: &[String],
    home: &std::path::Path,
) -> Option<String> {
    if super::guard::denied(command, deny) {
        return Some("Refused: this command matches an explicit user deny rule.".to_owned());
    }
    if !home.as_os_str().is_empty()
        && let Some(reason) =
            super::guard::hardline(command, home, std::env::current_exe().ok().as_deref())
    {
        return Some(format!("Refused by host safety floor: {reason}."));
    }
    None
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
    /// "critical", "confirm_all" or "conversation" (clarify/review).
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub target: Option<String>,
    /// Whether this approval may be remembered for the same category/target
    /// for the rest of this session.
    #[serde(default)]
    pub session_allow: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    memo: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Approve,
    ApproveSession,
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
            Action::ApproveSession => "Approved for this session",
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

impl Decision {
    /// Key remembered for the same critical category once the user chooses
    /// to allow it for this session. Dynamic scripts never qualify.
    pub(super) fn session_key(&self) -> Option<String> {
        if !self.session_allow {
            return None;
        }
        let category = self.category.as_deref()?;
        let memo = self.memo.as_deref()?;
        Some(format!("{category}:{memo}"))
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

    /// Stable binding for in-memory same-category session approvals. It
    /// excludes the held calls and revision so repeated critical actions in
    /// one session share it, while cwd, shell, config or hooks changes reset it.
    pub(super) fn approval_scope(&self, hooks: &hooks::Hooks) -> Result<String, String> {
        let m = &self.meta;
        let dir = std::fs::metadata(&m.cwd).map_err(|e| e.to_string())?;
        Ok(digest(json!([
            "approval",
            m.id,
            m.cwd,
            dir.dev(),
            dir.ino(),
            m.shell,
            self.config,
            hooks
        ])))
    }

    pub(super) fn request_decision(&mut self, hooks: &hooks::Hooks) -> Result<(), String> {
        let calls = self.held()?;
        let question = question(&calls[0].arguments);
        let commands: Vec<Value> = if question.is_none() {
            calls.iter().map(|c| c.arguments.clone()).collect()
        } else {
            Vec::new()
        };
        let (kind, prompt, options, origin, category, target, session_allow, memo) = match question
        {
            Some(Question {
                kind,
                prompt,
                options,
            }) => (
                kind,
                prompt,
                options,
                "conversation".to_owned(),
                None,
                None,
                false,
                None,
            ),
            None => {
                let ask = approval_ask(
                    calls,
                    self.confirm_all,
                    Path::new(&self.meta.cwd),
                    &BTreeSet::new(),
                    &[],
                )
                .unwrap_or_else(|| Ask {
                    origin: "confirm_all",
                    kind: None,
                    target: String::new(),
                    prompt: "Allow this command group once?".to_owned(),
                    session_allow: false,
                    memo: None,
                });
                let Ask {
                    origin,
                    kind,
                    target,
                    prompt,
                    session_allow,
                    memo,
                } = ask;
                (
                    Kind::Approval,
                    prompt,
                    Vec::new(),
                    origin.to_owned(),
                    kind.map(|kind| kind.as_str().to_owned()),
                    (!target.is_empty()).then_some(target),
                    session_allow,
                    memo,
                )
            }
        };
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
            origin,
            category,
            target,
            session_allow,
            memo,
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
                Action::ApproveSession => d.kind == Kind::Approval && !has_text && d.session_allow,
                Action::Answer => d.kind == Kind::Clarify && has_text,
                Action::Accept => d.kind == Kind::Review && !has_text,
                Action::Revise => d.kind != Kind::Clarify,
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
    pub fn allow_rules(&self) -> Vec<String> {
        super::state::load_allow_rules(self.general_dir())
    }

    pub fn add_allow_rule(&self, rule: &str) -> Result<Vec<String>, String> {
        let normalized = super::guard::normalize_allow_rule(rule)?;
        super::state::update_allow_rules(self.general_dir(), |rules| {
            let mut cleaned: Vec<String> = Vec::new();
            for existing in rules.drain(..) {
                if let Ok(rule) = super::guard::normalize_allow_rule(&existing)
                    && !cleaned.contains(&rule)
                {
                    cleaned.push(rule);
                }
            }
            if !cleaned.contains(&normalized) {
                if cleaned.len() >= 64 {
                    return Err("At most 64 allow rules can be stored.".to_owned());
                }
                cleaned.push(normalized);
            }
            *rules = cleaned;
            Ok(())
        })
    }

    pub fn remove_allow_rule(&self, rule: &str) -> Result<Vec<String>, String> {
        let normalized = super::guard::normalize_allow_rule(rule)
            .map_err(|_| "No such allow rule.".to_owned())?;
        super::state::update_allow_rules(self.general_dir(), |rules| {
            let before = rules.len();
            rules.retain(|existing| {
                super::guard::normalize_allow_rule(existing).ok().as_deref()
                    != Some(normalized.as_str())
            });
            if rules.len() == before {
                return Err("No such allow rule.".to_owned());
            }
            Ok(())
        })
    }

    pub async fn set_unattended(&self, id: &str, enabled: bool) -> Result<(), String> {
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        guard.ensure_settled()?;
        guard.stored.unattended = enabled;
        guard.save().map_err(|e| e.to_string())
    }

    pub async fn set_max_cost(&self, id: &str, limit: Option<f64>) -> Result<(), String> {
        if let Some(limit) = limit
            && (!limit.is_finite() || limit <= 0.0 || limit > 100_000.0)
        {
            return Err("max_cost_usd must be a positive number up to 100000.".to_owned());
        }
        let slot = self.slot(id).await?;
        let mut guard = slot.lock().await;
        let _writer = guard.begin_update()?;
        guard.ensure_settled()?;
        guard.stored.max_cost_usd = limit;
        guard.save().map_err(|e| e.to_string())
    }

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
        let call = [call(a)];
        assert!(question(&call[0].arguments).is_some());
        assert!(approval_ask(&call, false, Path::new("/tmp"), &BTreeSet::new(), &[]).is_none());
    }

    #[test]
    fn critical_actions_pause_while_local_work_and_confirm_flags_run() {
        let cwd = Path::new("/tmp");
        let make = |command: &str| [call(json!({"command": command, "confirm": false}))];
        for command in [
            "git -C x push origin main",
            "sudo id",
            "npm run deploy",
            "curl -X POST https://example.invalid",
            "rm -rf /etc/nginx",
        ] {
            let ask = approval_ask(&make(command), false, cwd, &BTreeSet::new(), &[])
                .unwrap_or_else(|| panic!("expected ask for {command}"));
            assert_eq!(ask.origin, "critical", "{command}");
            assert!(ask.session_allow, "{command}");
        }
        let batch = [
            call(json!({"command":"git status --short"})),
            call(json!({"command":"rm -rf build"})),
            call(json!({"command":"echo go && /bin/rm -f file"})),
            call(json!({"command":"pwd","confirm":true})),
            call(json!({"command":"jeeves mcp tools sample"})),
        ];
        assert!(approval_ask(&batch, false, cwd, &BTreeSet::new(), &[]).is_none());
        let strict = approval_ask(&batch, true, cwd, &BTreeSet::new(), &[]).unwrap();
        assert_eq!(strict.origin, "confirm_all");
        assert!(!strict.session_allow);

        // A repeated critical category is skipped only inside the same session
        // scope; dynamic scripts never receive a reusable memo.
        let push = approval_ask(
            &make("git push origin main"),
            false,
            cwd,
            &BTreeSet::new(),
            &[],
        )
        .unwrap();
        let memo = push.memo.clone().expect("push memo");
        let approved = BTreeSet::from([format!("external_irreversible:{memo}")]);
        assert!(approval_ask(&make("git push origin main"), false, cwd, &approved, &[]).is_none());
        assert!(approval_ask(&make("git push origin dev"), false, cwd, &approved, &[]).is_none());
        assert!(
            approval_ask(&make("git push upstream main"), false, cwd, &approved, &[]).is_some()
        );
        assert!(approval_ask(&make("npm publish"), false, cwd, &approved, &[]).is_some());
        let dynamic =
            approval_ask(&make("bash -c \"$CMD\""), false, cwd, &BTreeSet::new(), &[]).unwrap();
        assert!(!dynamic.session_allow);
        assert!(dynamic.memo.is_none());
    }

    #[test]
    fn approve_session_is_only_valid_for_a_reusable_critical_approval() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = StoredSession::default();
        s.meta.id = "session".into();
        s.meta.cwd = dir.path().display().to_string();
        s.state = Some(
            serde_json::from_value(json!({
                "history":[],"usage":[],"phase":{"Waiting":Reply{
                    state:Value::Null,text:String::new(),usage:Default::default(),
                    calls:vec![call(json!({"command":"git push origin main"}))]
                }}
            }))
            .unwrap(),
        );
        let hooks = hooks::Hooks::default();
        s.request_decision(&hooks).unwrap();
        let d = s.decision.as_ref().unwrap();
        assert_eq!(d.kind, Kind::Approval);
        assert_eq!(d.origin, "critical");
        assert_eq!(d.category.as_deref(), Some("external_irreversible"));
        assert_eq!(d.target.as_deref(), Some("git push origin"));
        assert!(d.session_allow);
        assert!(d.prompt.contains("git push origin"));
        let reply = DecisionReply {
            id: d.id.clone(),
            action: Action::ApproveSession,
            text: String::new(),
        };
        assert!(s.check_decision(&reply).is_ok());
        assert!(
            s.check_decision(&DecisionReply {
                action: Action::Approve,
                ..reply.clone()
            })
            .is_ok()
        );
        assert!(
            s.check_decision(&DecisionReply {
                action: Action::Revise,
                ..reply.clone()
            })
            .is_ok()
        );
        assert!(
            s.check_decision(&DecisionReply {
                action: Action::ApproveSession,
                text: "note".into(),
                ..reply
            })
            .is_err()
        );

        s.state = Some(
            serde_json::from_value(json!({
                "history":[],"usage":[],"phase":{"Waiting":Reply{
                    state:Value::Null,text:String::new(),usage:Default::default(),
                    calls:vec![call(json!({"command":"bash -c \"$CMD\""}))]
                }}
            }))
            .unwrap(),
        );
        s.decision = None;
        s.meta.decision_id = None;
        s.request_decision(&hooks).unwrap();
        let d = s.decision.as_ref().unwrap();
        assert!(!d.session_allow);
        let reply = DecisionReply {
            id: d.id.clone(),
            action: Action::ApproveSession,
            text: String::new(),
        };
        assert!(s.check_decision(&reply).is_err());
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
    #[test]
    fn allow_rules_skip_only_simple_matching_critical_actions() {
        let cwd = Path::new("/tmp");
        let make = |command: &str| [call(json!({"command": command}))];
        let rules = vec!["git push origin".to_owned()];
        assert!(
            approval_ask(
                &make("git push origin main"),
                false,
                cwd,
                &BTreeSet::new(),
                &rules,
            )
            .is_none()
        );
        assert!(
            approval_ask(
                &make("git push upstream main"),
                false,
                cwd,
                &BTreeSet::new(),
                &rules,
            )
            .is_some()
        );
        assert!(
            approval_ask(
                &make("git push origin main"),
                true,
                cwd,
                &BTreeSet::new(),
                &rules,
            )
            .is_some()
        );
        let opaque = vec!["bash -c".to_owned()];
        assert!(
            approval_ask(
                &make("bash -c \"$CMD\""),
                false,
                cwd,
                &BTreeSet::new(),
                &opaque,
            )
            .is_some()
        );
        assert!(
            approval_ask(
                &make("git push origin main && rm -rf /etc"),
                false,
                cwd,
                &BTreeSet::new(),
                &rules,
            )
            .is_some()
        );
    }

    #[test]
    fn allow_rules_are_user_config_persisted_and_validated() {
        let home = tempfile::tempdir().unwrap();
        let host = GeneralHost::open(home.path()).unwrap();
        assert!(host.allow_rules().is_empty());
        let rules = host.add_allow_rule("  Git   PUSH origin ").unwrap();
        assert_eq!(rules, ["git push origin"]);
        assert_eq!(host.add_allow_rule("git push origin").unwrap().len(), 1);
        assert!(host.add_allow_rule("git push; rm -rf /").is_err());
        assert!(host.add_allow_rule("git push $REF").is_err());
        let reopened = GeneralHost::open(home.path()).unwrap();
        assert_eq!(reopened.allow_rules(), ["git push origin"]);
        assert!(
            reopened
                .remove_allow_rule("git push origin")
                .unwrap()
                .is_empty()
        );
        assert!(reopened.remove_allow_rule("missing rule").is_err());
    }
}
