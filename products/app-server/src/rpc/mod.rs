//! JSON-RPC outlet: one request in, one response or notification stream out.
//!
//! Each domain under `rpc/` is a thin route file: parse `*Params` → call the owning module → wrap
//! into `*Response`. A route never holds business state; the turn is the one path that sends its own
//! response, because its notification ordering belongs to the turn.
use jeeves_engine_host::host::EventOutlet;
mod approvals;
mod config;
mod connectors;
mod executors;
mod handshake;
mod hosts;
mod maintenance;
mod memory;
mod memory_admin;
mod notices;
#[cfg(feature = "assistant")]
mod responsibility;
mod session;
mod support;
mod tasks;
mod turns;
mod wire;

use jeeves_engine_host::workbench::{self, EventSink, Server};
use jeeves_protocol::{
    ErrorObject, JSONRPC_VERSION, JsonRpcError, JsonRpcMessage, JsonRpcRequest, JsonRpcResponse,
    RequestId, codes,
};
use serde_json::Value;

use support::*;
use wire::*;

/// Handle one request. **A response is always sent out**: business errors go through JSON-RPC's
/// error object; they neither exit the process nor leave the client waiting until timeout.
pub async fn handle(server: &Server, request: JsonRpcRequest, sink: EventSink) {
    let id = request.id.clone();
    let message = match dispatch(server, &request.method, request.params.as_ref(), &id, &sink).await
    {
        Ok(Outcome::Value(result)) => JsonRpcMessage::Response(JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            result,
        }),
        Ok(Outcome::SelfSent) => return,
        Err(error) => JsonRpcMessage::Error(JsonRpcError {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: Some(id),
            error,
        }),
    };
    sink.response(message);
}

/// Every domain route claims its own methods; the first claim answers. What no route claims
/// reaches the memory center's own outlet, then the method-not-found error.
async fn dispatch(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    request_id: &RequestId,
    sink: &dyn EventOutlet,
) -> Result<Outcome, ErrorObject> {
    macro_rules! routes {
        ($($domain:ident),* $(,)?) => {
            $(
                if let Some(outcome) =
                    $domain::route(server, method, params, request_id, sink).await?
                {
                    return Ok(outcome);
                }
            )*
        };
    }
    #[cfg(feature = "assistant")]
    routes!(
        approvals,
        config,
        connectors,
        executors,
        handshake,
        hosts,
        maintenance,
        memory,
        memory_admin,
        notices,
        responsibility,
        session,
        tasks,
        turns
    );
    #[cfg(not(feature = "assistant"))]
    routes!(
        approvals,
        config,
        connectors,
        executors,
        handshake,
        hosts,
        maintenance,
        memory,
        memory_admin,
        notices,
        session,
        tasks,
        turns
    );
    match workbench::memory_center::handle(server, method, params).await {
        Some(result) => result.map(Outcome::Value),
        None => Err(ErrorObject {
            code: codes::METHOD_NOT_FOUND,
            message: format!("unknown method '{method}'"),
            data: None,
        }),
    }
}

#[cfg(test)]
#[path = "dispatch_tests.rs"]
mod dispatch_tests;
