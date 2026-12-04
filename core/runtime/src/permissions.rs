//! Session policy is human-controlled, durable, and checked at each tool boundary.

use jeeves_protocol::{PermissionMode, SessionPermissionResponse, SessionPermissionSetParams};
use jeeves_tools::{
    ToolCtx,
    approval::{ApprovalBroker, ApprovalOutcome, ApprovalRequest},
    permissions::{Authorization, AuthorizationFuture, ExecutionPolicy, proven_read_call, redact},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// Optional product-owned draft tools with narrower authority than an external action.
pub struct Intake {
    pub session: &'static str,
    pub handoff: &'static str,
    pub review: &'static str,
}

pub struct Policies {
    intake: Option<Intake>,
    rows: Mutex<Option<HashMap<String, (PermissionMode, i32)>>>,
    updates: tokio::sync::Mutex<()>,
    owners: Mutex<HashMap<String, String>>,
    pool: sqlx::SqlitePool,
}
impl Policies {
    pub async fn load(pool: sqlx::SqlitePool, intake: Option<Intake>) -> Arc<Self> {
        let rows = match jeeves_state::session_permissions::load(&pool).await {
            Ok(rows) => rows
                .into_iter()
                .map(|row| {
                    let mode = serde_json::from_value(serde_json::Value::String(row.mode))
                        .map_err(|e| e.to_string())?;
                    Ok((row.session_id, (mode, row.revision)))
                })
                .collect::<Result<HashMap<_, _>, String>>()
                .map_err(|error| {
                    eprintln!("(jeeves) invalid stored session policy; tools blocked: {error}")
                })
                .ok(),
            Err(error) => {
                eprintln!(
                    "(jeeves) cannot load session permissions; tool execution blocked: {error}"
                );
                None
            }
        };
        let owners = jeeves_state::dispatch::TaskDispatch::session_owners(&pool).await;
        let (rows, owners) = match owners {
            Ok(owners) => (rows, owners.into_iter().collect()),
            Err(error) => {
                eprintln!(
                    "(jeeves) cannot load task permission ownership; execution blocked: {error}"
                );
                (None, HashMap::new())
            }
        };
        Arc::new(Self {
            intake,
            rows: Mutex::new(rows),
            owners: Mutex::new(owners),
            updates: tokio::sync::Mutex::new(()),
            pool,
        })
    }
    pub fn bind_task(&self, execution: &str, owner: &str) -> Result<(), String> {
        let owner = self.owner(owner)?;
        if execution == owner {
            return Err("A task cannot own its own permission source".into());
        }
        self.owners
            .lock()
            .map_err(|_| "Permission ownership unavailable")?
            .insert(execution.into(), owner);
        Ok(())
    }
    pub fn owner(&self, session: &str) -> Result<String, String> {
        let owners = self
            .owners
            .lock()
            .map_err(|_| "Permission ownership unavailable")?;
        let mut current = session;
        for _ in 0..16 {
            match owners.get(current) {
                Some(owner) => current = owner,
                None => return Ok(current.into()),
            }
        }
        Err("Invalid cyclic task permission ownership".into())
    }
    pub fn snapshot(&self, session_id: &str) -> Result<Option<(PermissionMode, i32)>, String> {
        let session_id = self.owner(session_id)?;
        self.rows
            .lock()
            .map_err(|_| "Permission state unavailable")?
            .as_ref()
            .ok_or_else(|| "Permission state unavailable; restart after fixing storage".to_string())
            .map(|rows| rows.get(&session_id).copied())
    }
    pub fn note(&self, session: &str) -> &'static str {
        match self.snapshot(session) {
            Ok(Some((PermissionMode::ReadOnly, _))) => {
                "\nHuman session policy: read-only. Work in this session or its tasks is read-only. Subagent delegation is disabled."
            }
            Ok(Some((PermissionMode::Standard, _))) => {
                "\nHuman session policy: standard. Effects require explicit per-operation human approval. Subagent delegation is disabled. Approval is not task completion."
            }
            Ok(Some((PermissionMode::FullAccess, _))) => {
                "\nHuman session policy: full access within enabled capabilities, allowed roots and sandbox constraints. Do not infer broader authority."
            }
            _ => "",
        }
    }
    pub async fn view(
        &self,
        chat: &jeeves_state::Chat,
        session: &str,
        exec_enabled: bool,
        write_enabled: bool,
        delegate_enabled: bool,
    ) -> Result<SessionPermissionResponse, String> {
        if !chat
            .session_exists(session)
            .await
            .map_err(|error| error.to_string())?
        {
            return Err("Session not found".into());
        }
        let policy = self.snapshot(session)?;
        Ok(SessionPermissionResponse {
            session_id: session.into(),
            mode: policy.map(|(mode, _)| mode),
            revision: policy.map_or(0, |(_, revision)| revision),
            exec_enabled,
            write_enabled,
            delegate_enabled,
        })
    }
    pub fn broker(
        self: &Arc<Self>,
        session: &str,
        interactive: Option<Arc<dyn ApprovalBroker>>,
        legacy: Option<Arc<dyn ApprovalBroker>>,
    ) -> Arc<dyn ApprovalBroker> {
        Arc::new(SessionBroker {
            policies: self.clone(),
            session: session.into(),
            interactive,
            legacy,
        })
    }
    /// Keep the durable change and the in-memory policy publication together if the caller
    /// disconnects while SQLite is committing.
    pub async fn initialize(
        self: &Arc<Self>,
        session: &'static str,
        title: &'static str,
    ) -> anyhow::Result<bool> {
        let policies = Arc::clone(self);
        tokio::spawn(async move {
            let _guard = policies.updates.lock().await;
            let created =
                jeeves_state::session_permissions::initialize(&policies.pool, session, title)
                    .await?;
            if created {
                let mut rows = policies
                    .rows
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Permission state unavailable"))?;
                rows.as_mut()
                    .ok_or_else(|| anyhow::anyhow!("Permission state unavailable"))?
                    .insert(session.to_owned(), (PermissionMode::Standard, 1));
            }
            Ok(created)
        })
        .await?
    }

    pub async fn update(&self, params: &SessionPermissionSetParams) -> Result<(), String> {
        let _guard = self.updates.lock().await;
        if self.owner(&params.session_id)? != params.session_id {
            return Err("Change task permissions through its owning conversation".into());
        }
        let current = self.snapshot(&params.session_id)?;
        if current.map_or(0, |(_, revision)| revision) != params.expected_revision {
            return Err("Permission revision changed; reload before saving".into());
        }
        if params.mode == PermissionMode::FullAccess
            && current.map(|(mode, _)| mode) != Some(params.mode)
            && !params.confirm_full_access
        {
            return Err("Full access requires explicit human confirmation".into());
        }
        let mode = serde_json::to_value(params.mode).map_err(|e| e.to_string())?;
        let revision = jeeves_state::session_permissions::save(
            &self.pool,
            &params.session_id,
            mode.as_str().ok_or("Invalid mode")?,
            params.expected_revision,
        )
        .await
        .map_err(|e| e.to_string())?;
        self.rows
            .lock()
            .map_err(|_| "Permission state unavailable")?
            .as_mut()
            .ok_or("Permission state unavailable")?
            .insert(params.session_id.clone(), (params.mode, revision));
        eprintln!(
            "(jeeves) session {} permission changed to {:?} (revision {revision}); in-flight actions are not rolled back",
            params.session_id, params.mode
        );
        Ok(())
    }
}
const PREVIEW_LIMIT: usize = 8192;
const PREVIEW_FIELD_CHARS: usize = 1024;

/// What an approval shows: the redacted arguments, with long strings cut to their head.
///
/// A large write is an ordinary action, so a long argument is shortened rather than refused.
/// A one-time yes is keyed on this text; when anything was cut, the size and digest of the full
/// arguments are appended, so two writes that share a long prefix still ask separately.
pub(crate) fn approval_preview(args: serde_json::Value) -> String {
    let redacted = redact(args);
    let full = redacted.to_string();
    if full.len() <= PREVIEW_LIMIT {
        return full;
    }
    let digest = jeeves_kernel::workflow::digest(&[&full]);
    let marker = format!(
        " [preview truncated: full arguments {} bytes, sha256 {}]",
        full.len(),
        &digest[..16]
    );
    let mut shortened = shorten(redacted).to_string();
    let room = PREVIEW_LIMIT - marker.len();
    if shortened.len() > room {
        let mut cut = room;
        while !shortened.is_char_boundary(cut) {
            cut -= 1;
        }
        shortened.truncate(cut);
    }
    shortened + &marker
}

fn shorten(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::String(text) if text.chars().count() > PREVIEW_FIELD_CHARS => {
            let total = text.chars().count();
            let head: String = text.chars().take(PREVIEW_FIELD_CHARS).collect();
            serde_json::Value::String(format!("{head}… [{total} chars]"))
        }
        serde_json::Value::Object(map) => {
            serde_json::Value::Object(map.into_iter().map(|(k, v)| (k, shorten(v))).collect())
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(shorten).collect())
        }
        other => other,
    }
}

impl ExecutionPolicy for Policies {
    fn authorize(
        &self,
        ctx: ToolCtx,
        name: String,
        effect: jeeves_tools::ToolEffect,
        args: serde_json::Value,
    ) -> AuthorizationFuture {
        let policy = self.snapshot(&ctx.session_id);
        let pool = self.pool.clone();
        let operations = jeeves_state::operations::ToolOperations::new(pool.clone());
        let intake = self.intake.as_ref().filter(|i| i.session == ctx.session_id);
        let handoff = intake.is_some_and(|i| i.handoff == name);
        let owner_review =
            intake.is_some_and(|i| i.review == name) && effect == jeeves_tools::ToolEffect::Draft;
        Box::pin(async move {
            let policy = policy?;
            let read = effect.is_read()
                || proven_read_call(&name, &args)
                || handoff
                || (owner_review
                    && matches!(args["action"].as_str(), Some("list" | "capabilities")));
            let prior = if effect == jeeves_tools::ToolEffect::Send
                && let Some(run) = &ctx.task_run_id
            {
                operations.confirmed_send(run, &name, &args).await.map_err(|e| e.to_string())?
                    .map(|receipt| {
                        eprintln!("(jeeves) skipped duplicate {name} in run {run}: prior receipt exists");
                        format!("Already delivered in this run. This duplicate was not sent. Prior operation evidence: {receipt}")
                    })
            } else {
                None
            };
            use jeeves_security::{Action, Decision, Resource, Security, Subject};
            let action = if let Some(reason) = prior.as_deref() {
                Action::Unavailable(reason)
            } else if name == "delegate_task" {
                Action::Delegate
            } else if read {
                Action::Read
            } else if owner_review || effect == jeeves_tools::ToolEffect::Send {
                Action::Reviewed
            } else {
                Action::Write
            };
            let digest = jeeves_kernel::workflow::digest(&[&name, &args.to_string()]);
            let decision = Security(&pool)
                .authorize(
                    Subject {
                        id: &ctx.session_id,
                        run: ctx.task_run_id.as_deref(),
                        mode: policy.map(|p| p.0),
                    },
                    action,
                    Resource {
                        tool: &name,
                        digest: &digest,
                    },
                )
                .await
                .map_err(|e| e.to_string())?;
            if let Decision::Deny(reason) = decision {
                return Err(reason);
            }
            let revision = policy.map_or(0, |p| p.1);
            let mut approved = false;
            if decision == Decision::RequiresApproval {
                let broker = ctx
                    .approval
                    .as_ref()
                    .ok_or("This action needs a human approval channel")?;
                let preview = approval_preview(args);
                let outcome = broker
                    .request(ApprovalRequest {
                        tool: name,
                        args_preview: preview,
                        reason: "Standard session: confirm this operation once".into(),
                        timeout_secs: 120,
                        remember: None,
                        action: None,
                    })
                    .await;
                if !outcome.approved() {
                    return Err(outcome.refusal("action"));
                }
                approved = true;
            }
            Ok(Authorization { revision, approved })
        })
    }
    fn validate(&self, session: &str, revision: i32) -> Result<(), String> {
        if self.snapshot(session)?.map_or(0, |(_, v)| v) != revision {
            return Err(
                "Session permissions changed; this pending action is no longer authorized".into(),
            );
        }
        Ok(())
    }
}

pub struct SessionBroker {
    pub policies: Arc<Policies>,
    pub session: String,
    pub interactive: Option<Arc<dyn jeeves_tools::approval::ApprovalBroker>>,
    pub legacy: Option<Arc<dyn jeeves_tools::approval::ApprovalBroker>>,
}
impl jeeves_tools::approval::ApprovalBroker for SessionBroker {
    fn request(&self, request: ApprovalRequest) -> jeeves_tools::approval::ApprovalFut {
        match self.policies.snapshot(&self.session) {
            Ok(Some((PermissionMode::ReadOnly, _))) | Err(_) => {
                Box::pin(async { ApprovalOutcome::Withdrawn })
            }
            Ok(Some((PermissionMode::FullAccess, _))) if request.action.is_some() => {
                match &self.interactive {
                    Some(broker) => broker.request(request),
                    None => Box::pin(async { ApprovalOutcome::Withdrawn }),
                }
            }
            Ok(Some((PermissionMode::Standard, _))) => match &self.interactive {
                Some(broker) => broker.request(request),
                None => Box::pin(async { ApprovalOutcome::Withdrawn }),
            },
            Ok(Some((PermissionMode::FullAccess, _))) if self.legacy.is_some() => {
                Box::pin(async { ApprovalOutcome::Approved })
            }
            _ => match &self.legacy {
                Some(broker) => broker.request(request),
                None => Box::pin(async { ApprovalOutcome::Withdrawn }),
            },
        }
    }
}

#[cfg(test)]
mod preview_tests {
    use super::approval_preview;

    #[test]
    fn a_large_write_is_previewed_not_refused() {
        let content = "x".repeat(20_000);
        let preview = approval_preview(serde_json::json!({"path": "big.py", "content": content}));
        assert!(preview.len() <= 8192 + 200, "{}", preview.len());
        assert!(preview.contains("big.py"), "the target stays visible");
        assert!(preview.contains("truncated"), "the cut is stated");
    }

    #[test]
    fn two_large_writes_with_the_same_prefix_get_different_previews() {
        let shared = "y".repeat(10_000);
        let first =
            approval_preview(serde_json::json!({"path": "a.py", "content": format!("{shared}1")}));
        let second =
            approval_preview(serde_json::json!({"path": "a.py", "content": format!("{shared}2")}));
        assert_ne!(
            first, second,
            "a one-time yes must not carry over to a different action"
        );
    }

    #[test]
    fn a_small_preview_is_unchanged() {
        let args = serde_json::json!({"path": "a.py", "token": "secret"});
        assert_eq!(
            approval_preview(args),
            r#"{"path":"a.py","token":"[redacted]"}"#
        );
    }
}
