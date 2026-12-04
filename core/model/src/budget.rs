//! Per-agent-node limits charged at the model boundary, including follow-up requests.
use crate::{CreateRequest, CreateResponse, Provider, ProviderError, Resolved, TextSink, tokens};
use std::{future::Future, pin::Pin, sync::Arc};
use tokio::sync::Mutex;

struct Remaining {
    calls: u32,
    tokens: i64,
}

struct Limited {
    inner: Arc<dyn Provider>,
    remaining: Mutex<Remaining>,
}

pub fn limited(model: Resolved, calls: u32, tokens: u32) -> Resolved {
    Resolved {
        client: Arc::new(Limited {
            inner: model.client,
            remaining: Mutex::new(Remaining {
                calls,
                tokens: i64::from(tokens),
            }),
        }),
        ..model
    }
}

type Reply<'a> = Pin<Box<dyn Future<Output = Result<CreateResponse, ProviderError>> + Send + 'a>>;

impl Limited {
    async fn invoke(
        &self,
        mut request: CreateRequest,
        sink: Option<TextSink>,
    ) -> Result<CreateResponse, ProviderError> {
        let mut remaining = self.remaining.lock().await;
        let estimate = tokens::estimate_messages(&request.messages)
            + tokens::estimate_tools(&request.tools)
            + request
                .system_text()
                .as_deref()
                .map(tokens::estimate_text)
                .unwrap_or(0);
        let room = remaining.tokens.saturating_sub(estimate as i64);
        if remaining.calls == 0 || room <= 0 {
            return Err(ProviderError::Api(
                "Agent node model budget exhausted".into(),
            ));
        }
        remaining.calls -= 1;
        request.max_tokens = request
            .max_tokens
            .min(i32::try_from(room).unwrap_or(i32::MAX));
        let available = remaining.tokens;
        remaining.tokens = 0;
        let response = match sink {
            Some(sink) => self.inner.stream(request, sink).await,
            None => self.inner.create(request).await,
        }?;
        if response.usage.incomplete {
            return Err(ProviderError::Api(
                "Cannot verify agent node token spend".into(),
            ));
        }
        let used = response
            .usage
            .input_tokens
            .saturating_add(response.usage.output_tokens);
        if used < 0 || used > available {
            return Err(ProviderError::Api(
                "Agent node exceeded its token budget".into(),
            ));
        }
        remaining.tokens = available - used;
        Ok(response)
    }
}

impl Provider for Limited {
    fn continuation_route(&self, model: &str) -> Option<String> {
        self.inner.continuation_route(model)
    }
    fn validate_continuation(&self, request: &CreateRequest) -> Result<(), ProviderError> {
        self.inner.validate_continuation(request)
    }
    fn create(&self, request: CreateRequest) -> Reply<'_> {
        Box::pin(self.invoke(request, None))
    }
    fn stream(&self, request: CreateRequest, sink: TextSink) -> Reply<'_> {
        Box::pin(self.invoke(request, Some(sink)))
    }
}
