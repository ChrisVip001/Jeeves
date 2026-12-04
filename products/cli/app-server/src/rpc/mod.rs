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
use jeeves_protocol::{ErrorObject, JsonRpcRequest, RequestId, codes};
use serde_json::Value;

use support::*;
use wire::*;

/// Handle one request. **A response is always sent out**: business errors go through JSON-RPC's
/// error object; they neither exit the process nor leave the client waiting until timeout.
pub async fn handle(server: &Server, request: JsonRpcRequest, sink: EventSink) {
    let id = request.id.clone();
    let route = dispatch(server, &request.method, request.params.as_ref(), &id, &sink);
    if let Some(message) = jeeves_runtime::rpc::respond(id.clone(), route).await {
        sink.response(message);
    }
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
    let domain = method.split_once('/').map(|(domain, _)| domain);
    let capability = match domain {
        Some("browser" | "desktop") => Some("computer-use"),
        Some("responsibility" | "schedule") => Some("personal-ops"),
        Some("connector")
            if method.starts_with("connector/settings")
                || method == jeeves_protocol::methods::CONNECTOR_OAUTH_START =>
        {
            Some("personal-ops")
        }
        _ => None,
    };
    let needs_network = domain == Some("browser")
        || method == jeeves_protocol::methods::CONNECTOR_OAUTH_START
        || method == jeeves_protocol::methods::CAPABILITY_PROBE;
    if capability.is_some() || needs_network {
        server.host.settings.read(|settings| {
            if let Some(id) = capability
                && !settings.has_capability(id)
            {
                return Err(ErrorObject::new(
                    codes::METHOD_NOT_FOUND,
                    format!("{method} requires capability {id}"),
                ));
            }
            if needs_network && !settings.permits_network() {
                return Err(ErrorObject::new(
                    codes::INVALID_PARAMS,
                    format!("{method} requires network permission"),
                ));
            }
            Ok(())
        })?;
    }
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
        None => Err(ErrorObject::new(
            codes::METHOD_NOT_FOUND,
            format!("unknown method '{method}'"),
        )),
    }
}

#[cfg(test)]
#[path = "dispatch_tests.rs"]
mod dispatch_tests;
