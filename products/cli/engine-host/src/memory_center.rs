//! Thin host adapter for the memory-owned center views.

use jeeves_memory::center::{CompactHost, MemoryCenterHost};
use jeeves_protocol::{ContextUsage, ErrorObject};
use serde_json::Value;

#[cfg(test)]
pub use jeeves_context::usage::usage_of;
#[cfg(test)]
pub use jeeves_memory::center::preview_of;

impl MemoryCenterHost for crate::Server {
    fn tenant_memory(&self) -> bool {
        self.settings().tenant_memory()
    }
    fn home(&self) -> std::path::PathBuf {
        self.home()
    }

    fn ledger(&self) -> &jeeves_state::Ledger {
        &self.engine.ledger
    }

    fn context_usage(&self, session_id: &str) -> Option<ContextUsage> {
        self.sessions
            .context_usage
            .lock()
            .ok()
            .and_then(|map| map.get(session_id).cloned())
    }
}

impl CompactHost for crate::Server {
    fn chat(&self) -> &jeeves_state::Chat {
        &self.engine.chat
    }

    fn runs(&self) -> &jeeves_state::Runs {
        &self.engine.runs
    }

    fn resolved(&self) -> Option<jeeves_model::Resolved> {
        self.resolved()
    }

    fn active_turn_ids(&self, session_id: &str) -> Vec<String> {
        self.active_turns(Some(session_id))
            .into_iter()
            .map(|(turn, _, _)| turn)
            .collect()
    }

    fn meter(
        &self,
        resolved: &jeeves_model::Resolved,
        session_id: &str,
        turn: &str,
        run: Option<&str>,
    ) -> jeeves_model::Resolved {
        jeeves_model::meter::metered(
            &self.engine.pool,
            resolved,
            session_id,
            turn,
            run,
            "summary",
        )
    }

    fn new_turn_id(&self) -> String {
        jeeves_runtime::turn_lifecycle::new_turn_id()
    }
}

pub async fn handle(
    server: &crate::Server,
    method: &str,
    params: Option<&Value>,
) -> Option<Result<Value, ErrorObject>> {
    jeeves_memory::center::handle(server, method, params).await
}

pub async fn compact_session(
    server: &crate::Server,
    session_id: &str,
    focus: Option<&str>,
) -> Result<jeeves_protocol::SessionCompactResponse, ErrorObject> {
    jeeves_memory::center::compact_session(server, session_id, focus).await
}

#[cfg(test)]
#[path = "memory_center_tests.rs"]
mod memory_center_tests;
