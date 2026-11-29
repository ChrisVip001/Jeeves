#[cfg(not(feature = "assistant"))]
use crate::headless as interaction;
#[cfg(feature = "assistant")]
use crate::interaction;
use crate::{EventSink, Server, rpc_error::invalid};
use jeeves_protocol::{ErrorObject, SessionPermissionResponse, SessionPermissionSetParams};
use jeeves_runtime::permissions::Intake;
pub(crate) use jeeves_runtime::permissions::Policies;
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
        self.host.permissions.note(session)
    }
    pub(crate) async fn permission_view(
        &self,
        session: &str,
    ) -> Result<SessionPermissionResponse, ErrorObject> {
        let settings = self.settings();
        self.host
            .permissions
            .view(
                &self.engine.chat,
                session,
                settings.exec_enabled,
                settings.write_enabled,
                settings.delegate_enabled,
            )
            .await
            .map_err(invalid)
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
        Some(self.host.permissions.broker(
            session,
            self.approval_bridge_forced(turn, sink),
            self.approval_bridge(turn, sink),
        ))
    }
}
