//! Capability extension contracts decoupling engine runtime & harness from domain packs.
use anyhow::Result;
pub use jeeves_engine::strategy::CapabilityPackSpec;
use jeeves_tools::ToolRegistry;
use jeeves_verification::verify::Acceptance;
use sqlx::SqlitePool;
use std::{future::Future, path::Path, pin::Pin};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Bound session returned by an evidence-scoped or chat capability procedure.
pub trait BoundSession: Send {
    fn rules(&self) -> &str;
    fn restrict(&self, registry: ToolRegistry) -> ToolRegistry;
    fn render(&self) -> BoxFuture<'_, (String, bool)>;
    fn incomplete_reason(&self) -> &'static str;
}

/// Resolved evidence scope injected into a Harness turn round.
pub struct ScopeProjection {
    pub session: Option<Box<dyn BoundSession>>,
    pub registry: Option<ToolRegistry>,
    pub system_override: Option<String>,
    pub message_override: Option<String>,
    pub system_appendix: Option<String>,
}

/// Optional chat-level capability procedure (such as `/web_research`).
pub trait ChatProcedure: Send + Sync {
    fn open(&self) -> BoxFuture<'_, Result<Box<dyn BoundSession>>>;
}

/// Host-injected capability scope adapter implemented by capability packs (e.g. `jeeves-research-pack`).
pub trait EvidenceScopeService: Send + Sync {
    fn review_prefix(&self) -> &'static str;

    fn resolve<'a>(
        &'a self,
        pool: &'a SqlitePool,
        run: &'a str,
        home: &'a Path,
        registry: &'a ToolRegistry,
        is_resume: bool,
        current_message: &'a str,
    ) -> BoxFuture<'a, Result<Option<ScopeProjection>>>;

    fn verify_delivery<'a>(
        &'a self,
        pool: &'a SqlitePool,
        task: &'a str,
        run: &'a str,
        home: &'a Path,
        reply: &'a str,
    ) -> BoxFuture<'a, Result<()>>;

    fn check_acceptance(&self, checks: &[Acceptance]) -> Result<(), String> {
        jeeves_verification::verify::check_evidence_only_acceptance(checks)
    }
}
