//! Admit an effect before dispatch. A failed observation commit leaves the effect in doubt.
use std::fmt::{self, Display};
use std::future::Future;

/// Only adjacent operations certified as concurrent reads may share a dispatch boundary.
pub fn batches<T>(
    operations: impl IntoIterator<Item = T>,
    concurrent_read: impl Fn(&T) -> bool,
) -> Vec<Vec<T>> {
    let mut batches: Vec<Vec<T>> = Vec::new();
    let mut shared = false;
    for operation in operations {
        let read = concurrent_read(&operation);
        if read
            && shared
            && let Some(open) = batches.last_mut()
        {
            open.push(operation);
        } else {
            batches.push(vec![operation]);
        }
        shared = read;
    }
    batches
}

pub struct DispatchIntent(());
pub struct Dispatched(());

impl DispatchIntent {
    pub async fn record<E>(commit: impl Future<Output = Result<(), E>>) -> Result<Self, E> {
        commit.await?;
        Ok(Self(()))
    }

    /// Consumes the intent. A second invocation requires a new admission.
    pub async fn invoke<T>(self, action: impl Future<Output = T>) -> (T, Dispatched) {
        (action.await, Dispatched(()))
    }
}

#[derive(Debug)]
pub struct Unconfirmed<E>(pub E);

impl<E: Display> Display for Unconfirmed<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Dispatched effect has no confirmed outcome: {}", self.0)
    }
}

impl Dispatched {
    pub async fn confirm<E>(
        self,
        commit: impl Future<Output = Result<(), E>>,
    ) -> Result<(), Unconfirmed<E>> {
        commit.await.map_err(Unconfirmed)
    }
}
