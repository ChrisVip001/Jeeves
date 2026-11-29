//! Narrow capabilities the product layer may use from a JSON-RPC host.
use jeeves_config::Settings;
use jeeves_protocol::{JsonRpcMessage, ServerNotification};
use jeeves_state::completions::Completions;
use jeeves_tools::notify::Notifier;
use sqlx::sqlite::SqlitePool;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::Mutex as AsyncMutex;

/// The response and notification outlet, without the transport that carries the frames.
pub trait EventOutlet: Clone + Send + Sync + 'static {
    fn notification(&self, notification: ServerNotification);
    fn response(&self, response: JsonRpcMessage);
}

/// The host slice owned by `applications/engine-server`, never by `engine/*`.
pub trait AssistantHost: Clone + Send + Sync + 'static {
    fn pool(&self) -> &SqlitePool;
    fn completions(&self) -> &Arc<Completions>;
    fn completion_lock(&self) -> &Arc<AsyncMutex<()>>;
    fn settings(&self) -> Settings;
    fn notifier(&self) -> Option<Arc<dyn Notifier>>;
    fn flush_completion_notices(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}
