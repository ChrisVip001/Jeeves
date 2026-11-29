//! Physical transport admission and response headers for one logical model invocation.
use crate::provider::ProviderError;
use std::{future::Future, pin::Pin, sync::Arc};

pub type Receipt<'a, T> = Pin<Box<dyn Future<Output = Result<T, ProviderError>> + Send + 'a>>;

pub trait Journal: Send + Sync {
    fn dispatch(&self) -> Receipt<'_, i64>;
    fn received(&self, id: i64, status: Option<u16>) -> Receipt<'_, ()>;
}

tokio::task_local! { static CURRENT: Arc<dyn Journal>; }

pub async fn with_journal<T>(journal: Arc<dyn Journal>, request: impl Future<Output = T>) -> T {
    CURRENT.scope(journal, request).await
}

pub(crate) async fn send<F: Future<Output = Result<reqwest::Response, ProviderError>>>(
    attempt: F,
) -> Result<reqwest::Response, ProviderError> {
    let Ok(journal) = CURRENT.try_with(Arc::clone) else {
        return attempt.await;
    };
    let id = journal.dispatch().await?;
    let result = attempt.await;
    journal
        .received(
            id,
            result
                .as_ref()
                .ok()
                .map(|response| response.status().as_u16()),
        )
        .await?;
    result
}
