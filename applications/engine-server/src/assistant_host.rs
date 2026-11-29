use crate::{EventSink, Server};
use jeeves_assistant::host::{AssistantHost, EventOutlet};
use jeeves_config::Settings;
use jeeves_protocol::{JsonRpcMessage, ServerNotification};
use jeeves_state::completions::Completions;
use jeeves_tools::notify::Notifier;
use sqlx::sqlite::SqlitePool;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::Mutex as AsyncMutex;

impl EventOutlet for EventSink {
    fn notification(&self, notification: ServerNotification) {
        self.notification(notification);
    }

    fn response(&self, response: JsonRpcMessage) {
        self.response(response);
    }
}

impl AssistantHost for Server {
    fn pool(&self) -> &SqlitePool {
        &self.engine.pool
    }

    fn completions(&self) -> &Arc<Completions> {
        &self.engine.completions
    }

    fn completion_lock(&self) -> &Arc<AsyncMutex<()>> {
        &self.engine.completion_lock
    }

    fn settings(&self) -> Settings {
        self.settings()
    }

    fn notifier(&self) -> Option<Arc<dyn Notifier>> {
        self.notifier()
    }

    fn flush_completion_notices(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(self.flush_completion_notices())
    }
}
