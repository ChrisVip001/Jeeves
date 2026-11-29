#[cfg(not(feature = "assistant"))]
use crate::headless as interaction;
#[cfg(feature = "assistant")]
use crate::interaction;
use crate::{EventSink, Server, rpc_error::invalid};
use jeeves_protocol::{
    ErrorObject, PermissionMode, SessionPermissionResponse, SessionPermissionSetParams,
};
pub(crate) use jeeves_runtime::permissions::Policies;
use jeeves_runtime::permissions::{Intake, SessionBroker};
use std::sync::Arc;

pub(crate) async fn load(pool: sqlx::SqlitePool) -> Arc<Policies> {
    Policies::load(
        pool,
        Some(Intake {
            session: interaction::MAIN_SESSION,
            handoff: interaction::task_tool::NAME,
            review: "recurring_work",
        }),
    )
    .await
}

impl Server {
    pub(crate) fn permission_note(&self, session: &str) -> &'static str {
        match self.host.permissions.snapshot(session) {
            Ok(Some((PermissionMode::ReadOnly, _))) => {
                "\nHuman session policy: read-only. Work in this session or its tasks is read-only. The delegate_task subagent tool is unavailable."
            }
            Ok(Some((PermissionMode::Standard, _))) => {
                "\nHuman session policy: standard. Effects require explicit per-operation human approval. The delegate_task subagent tool is unavailable. Approval is not task completion."
            }
            Ok(Some((PermissionMode::FullAccess, _))) => {
                "\nHuman session policy: full access within enabled capabilities, allowed roots and sandbox constraints. Do not infer broader authority."
            }
            _ => "",
        }
    }
    pub(crate) async fn permission_view(
        &self,
        session: &str,
    ) -> Result<SessionPermissionResponse, ErrorObject> {
        if self
            .engine
            .chat
            .session(session)
            .await
            .map_err(invalid)?
            .is_none()
        {
            return Err(invalid("Session not found"));
        }
        let policy = self.host.permissions.snapshot(session).map_err(invalid)?;
        let settings = self.settings();
        Ok(SessionPermissionResponse {
            session_id: session.into(),
            mode: policy.map(|(mode, _)| mode),
            revision: policy.map_or(0, |(_, v)| v),
            exec_enabled: settings.exec_enabled,
            write_enabled: settings.write_enabled,
            delegate_enabled: settings.delegate_enabled,
        })
    }
    pub(crate) async fn set_permission(
        &self,
        params: SessionPermissionSetParams,
        sink: &EventSink,
    ) -> Result<SessionPermissionResponse, ErrorObject> {
        self.host
            .permissions
            .update(&params)
            .await
            .map_err(invalid)?;
        self.host.browser.pause_owner(&params.session_id).await;
        let turns = self
            .active_turns(None)
            .into_iter()
            .filter(|(_, session, _)| {
                self.host
                    .permissions
                    .owner(session)
                    .is_ok_and(|owner| owner == params.session_id)
            });
        if let Ok(mut pending) = self.sessions.approvals.lock() {
            for (turn_id, _, _) in turns {
                pending.remove(&turn_id);
            }
        }

        let view = self.permission_view(&params.session_id).await?;
        sink.notification(jeeves_protocol::ServerNotification::PermissionChanged(
            view.clone(),
        ));
        Ok(view)
    }
    pub(crate) fn session_approval(
        &self,
        session: &str,
        turn: &str,
        sink: &EventSink,
    ) -> Option<Arc<dyn jeeves_tools::approval::ApprovalBroker>> {
        Some(Arc::new(SessionBroker {
            policies: self.host.permissions.clone(),
            session: session.into(),
            interactive: self.approval_bridge_forced(turn, sink),
            legacy: self.approval_bridge(turn, sink),
        }))
    }
}
