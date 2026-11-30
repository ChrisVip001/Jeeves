//! Task status reporter draining frozen channel notices.
use anyhow::Result;
pub use jeeves_protocol::ChannelNotice;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::Mutex;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait ReportDeps: Send + Sync {
    fn claim(&self) -> BoxFuture<'_, Result<Option<ChannelNotice>>>;
    fn send<'a>(&'a self, notice: &'a ChannelNotice) -> BoxFuture<'a, Result<String>>;
    fn ack<'a>(&'a self, id: &'a str, remote_id: &'a str) -> BoxFuture<'a, Result<()>>;
    fn on_log(&self, text: &str);
}

#[derive(Clone)]
pub struct TaskReporter {
    deps: Arc<dyn ReportDeps>,
    draining: Arc<Mutex<()>>,
}

impl TaskReporter {
    pub fn new(deps: Arc<dyn ReportDeps>) -> Self {
        Self {
            deps,
            draining: Arc::new(Mutex::new(())),
        }
    }

    pub async fn drain(&self) {
        let Ok(_guard) = self.draining.try_lock() else {
            return;
        };
        loop {
            let notice = match self.deps.claim().await {
                Ok(Some(notice)) => notice,
                Ok(None) => return,
                Err(error) => {
                    self.deps
                        .on_log(&format!("Could not claim channel notices: {error}"));
                    return;
                }
            };
            match self.deps.send(&notice).await {
                Ok(remote_id) => {
                    if let Err(error) = self.deps.ack(&notice.id, &remote_id).await {
                        self.deps
                            .on_log(&format!("Check channel notice {}: {error}", notice.id));
                    }
                }
                Err(error) => {
                    self.deps
                        .on_log(&format!("Check channel notice {}: {error}", notice.id));
                }
            }
        }
    }
}
