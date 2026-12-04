use crate::headless as interaction;
use crate::{Server, rpc_error::invalid};
use jeeves_protocol::{ErrorObject, SessionPermissionResponse, SessionPermissionSetParams};
use jeeves_runtime::events::EventOutlet;
use jeeves_runtime::permissions::Intake;
pub use jeeves_runtime::permissions::Policies;
use std::sync::Arc;

pub async fn load(pool: sqlx::SqlitePool) -> Arc<Policies> {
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
    pub fn permission_note(&self, session: &str) -> &'static str {
        self.host.permissions.note(session)
    }
    pub async fn permission_view(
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
    pub async fn set_permission(
        &self,
        params: SessionPermissionSetParams,
        sink: &dyn crate::host::EventOutlet,
    ) -> Result<SessionPermissionResponse, ErrorObject> {
        self.host
            .permissions
            .update(&params)
            .await
            .map_err(invalid)?;
        self.publish_permission(&params.session_id, sink).await
    }

    pub(crate) async fn publish_permission(
        &self,
        session_id: &str,
        sink: &dyn crate::host::EventOutlet,
    ) -> Result<SessionPermissionResponse, ErrorObject> {
        self.host.browser.pause_owner(session_id).await;
        let turns = self
            .active_turns(None)
            .into_iter()
            .filter(|(_, session, _)| {
                self.host
                    .permissions
                    .owner(session)
                    .is_ok_and(|owner| owner == session_id)
            });
        for (turn_id, _, _) in turns {
            self.sessions.approvals.drop_turn(&turn_id);
        }

        let view = self.permission_view(session_id).await?;
        sink.notification(jeeves_protocol::ServerNotification::PermissionChanged(
            view.clone(),
        ));
        Ok(view)
    }
    pub fn session_approval(
        &self,
        session: &str,
        turn: &str,
        sink: &dyn EventOutlet,
    ) -> Option<Arc<dyn jeeves_tools::approval::ApprovalBroker>> {
        Some(self.host.permissions.broker(
            session,
            self.approval_bridge_forced(turn, sink),
            self.approval_bridge(turn, sink),
        ))
    }
}
