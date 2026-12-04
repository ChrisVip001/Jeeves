//! Bind each model invocation to its runtime owner before contact with the provider.
use jeeves_provider::{CreateRequest, CreateResponse, Provider, ProviderError, Resolved, TextSink};
use std::{future::Future, pin::Pin, sync::Arc};

type Reply<'a> = Pin<Box<dyn Future<Output = Result<CreateResponse, ProviderError>> + Send + 'a>>;

pub fn metered(
    pool: &sqlx::SqlitePool,
    resolved: &Resolved,
    session: &str,
    turn: &str,
    run: Option<&str>,
    purpose: &'static str,
) -> Resolved {
    for_owner(pool, resolved, session, turn, None, run, purpose)
}

pub fn for_owner(
    pool: &sqlx::SqlitePool,
    resolved: &Resolved,
    session: &str,
    turn: &str,
    task: Option<&str>,
    run: Option<&str>,
    purpose: &'static str,
) -> Resolved {
    let meter = Meter {
        pool: pool.clone(),
        task: task.map(str::to_owned),
        inner: resolved.client.clone(),
        provider: resolved.provider_id.clone(),
        session: session.to_owned(),
        turn: turn.to_owned(),
        run: run.map(str::to_owned),
        purpose,
    };
    Resolved {
        client: Arc::new(meter),
        ..resolved.clone()
    }
}

tokio::task_local! { static FIRST_TARGET: std::cell::Cell<Option<i64>>; }

/// Every selected target retains the identity of the original logical call.
pub struct Grouped(pub Arc<dyn Provider>);

impl Provider for Grouped {
    fn create(&self, request: CreateRequest) -> Reply<'_> {
        Box::pin(FIRST_TARGET.scope(std::cell::Cell::new(None), self.0.create(request)))
    }
    fn stream(&self, request: CreateRequest, sink: TextSink) -> Reply<'_> {
        Box::pin(FIRST_TARGET.scope(std::cell::Cell::new(None), self.0.stream(request, sink)))
    }
}

struct Transport {
    pool: sqlx::SqlitePool,
    request: i64,
}

impl jeeves_provider::attempts::Journal for Transport {
    fn dispatch(&self) -> jeeves_provider::attempts::Receipt<'_, i64> {
        Box::pin(async {
            jeeves_state::model_calls::begin_attempt(&self.pool, self.request)
                .await
                .map_err(db_error)
        })
    }
    fn received(&self, id: i64, status: Option<u16>) -> jeeves_provider::attempts::Receipt<'_, ()> {
        Box::pin(async move {
            jeeves_state::model_calls::attempt_received(&self.pool, id, status)
                .await
                .map_err(db_error)?;
            Ok(())
        })
    }
}

struct Meter {
    task: Option<String>,
    pool: sqlx::SqlitePool,
    inner: Arc<dyn Provider>,
    provider: String,
    session: String,
    turn: String,
    run: Option<String>,
    purpose: &'static str,
}

/// A caller can drop an in-flight stream on interruption, timeout or grant revocation.
struct PendingRequest {
    id: i64,
    pool: sqlx::SqlitePool,
    finished: bool,
}
impl Drop for PendingRequest {
    fn drop(&mut self) {
        if !self.finished {
            let pool = self.pool.clone();
            let id = self.id;
            tokio::spawn(async move {
                if let Err(error) = jeeves_state::model_calls::interrupt_request(&pool, id).await {
                    eprintln!("(jeeves) interrupted model request could not be closed: {error}");
                }
            });
        }
    }
}

fn db_error(error: sqlx::Error) -> ProviderError {
    ProviderError::Api(format!("Cannot record model request: {error}"))
}

impl Meter {
    async fn charge_reported(&self) -> Result<(), ProviderError> {
        if self.task.is_some() || self.run.is_some() {
            jeeves_state::Usage::new(self.pool.clone())
                .charge_pending(self.task.as_deref(), self.run.as_deref())
                .await
                .map_err(|e| {
                    ProviderError::Api(format!("Cannot charge reported model usage: {e}"))
                })?;
        }
        Ok(())
    }

    async fn invoke(
        &self,
        request: CreateRequest,
        stream: Option<TextSink>,
    ) -> Result<CreateResponse, ProviderError> {
        self.inner.validate_continuation(&request)?;
        self.charge_reported().await?;
        let id = jeeves_state::model_calls::open_request(
            &self.pool,
            &jeeves_state::model_calls::RequestOwner {
                session: &self.session,
                turn: &self.turn,
                task: self.task.as_deref(),
                run: self.run.as_deref(),
                purpose: self.purpose,
                provider: &self.provider,
                model: &request.model,
                logical_request_id: FIRST_TARGET.try_with(std::cell::Cell::get).ok().flatten(),
            },
        )
        .await
        .map_err(db_error)?;
        let _ = FIRST_TARGET.try_with(|first| {
            if first.get().is_none() {
                first.set(Some(id));
            }
        });
        let mut pending = PendingRequest {
            id,
            pool: self.pool.clone(),
            finished: false,
        };
        let invocation = match stream {
            Some(sink) => self.inner.stream(request, sink),
            None => self.inner.create(request),
        };
        let result = jeeves_provider::attempts::with_journal(
            Arc::new(Transport {
                pool: self.pool.clone(),
                request: id,
            }),
            invocation,
        )
        .await;
        let usage = result
            .as_ref()
            .ok()
            .map(|r| r.usage)
            .filter(|usage| !usage.incomplete);
        let termination = match &result {
            Ok(r) => serde_json::to_value(r.stop_reason).expect("stop reason is an enum"),
            Err(_) => serde_json::Value::String("failed".into()),
        };
        let reported = usage.map(|u| jeeves_state::model_calls::ReportedUsage {
            input_tokens: u.input_tokens,
            output_tokens: u.output_tokens,
            cache_read: u.cache_read_input_tokens,
            cache_creation: u.cache_creation_input_tokens,
        });
        jeeves_state::model_calls::finish_request(
            &self.pool,
            id,
            termination.as_str(),
            reported.as_ref(),
        )
        .await
        .map_err(db_error)?;
        pending.finished = true;
        self.charge_reported().await?;
        result
    }
}
impl Provider for Meter {
    fn continuation_route(&self, model: &str) -> Option<String> {
        self.inner.continuation_route(model)
    }
    fn create(&self, request: CreateRequest) -> Reply<'_> {
        Box::pin(self.invoke(request, None))
    }
    fn stream(&self, request: CreateRequest, sink: TextSink) -> Reply<'_> {
        Box::pin(self.invoke(request, Some(sink)))
    }
}
