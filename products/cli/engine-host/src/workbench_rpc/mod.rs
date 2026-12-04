//! Shared workbench RPC admission, parameter validation and dispatch.
use crate::{Server, extension::ConversationExtension, host::EventOutlet};
use jeeves_protocol::{ErrorObject, RequestId, codes, methods};
use serde_json::Value;
use support::*;
use wire::*;

mod approvals;
mod config;
mod connectors;
mod executors;
mod hosts;
mod memory;
mod notices;
mod session;
mod support;
mod tasks;
mod turns;
mod wire;

pub use support::respond;

/// Apply the profile before dispatch. An unclaimed method can be handled by the product shell.
pub async fn route(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    id: &RequestId,
    sink: &dyn EventOutlet,
    extension: &dyn ConversationExtension,
) -> Result<Option<Outcome>, ErrorObject> {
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
    let result = match domain {
        Some("approval") => approvals::route(server, method, params, sink, extension).await?,
        Some("config" | "model" | "usage") => config::route(server, method, params, sink).await?,
        Some("capability" | "connector") => connectors::route(server, method, params).await?,
        Some("browser" | "engine" | "executor") => executors::route(server, method, params).await?,
        Some("desktop" | "device") => hosts::route(server, method, params).await?,
        Some("memory") => memory::route(server, method, params).await?,
        Some("channel") => notices::route(server, method, params).await?,
        Some("session") => session::route(server, method, params, sink, extension).await?,
        Some("task" | "todo") => tasks::route(server, method, params, sink, extension).await?,
        Some("turn") => turns::route(server, method, params, id, sink, extension).await?,
        _ => None,
    };
    if result.is_some() {
        return Ok(result);
    }
    crate::memory_center::handle(server, method, params)
        .await
        .transpose()
        .map(|value| value.map(Outcome::Value))
}

#[cfg(test)]
mod wire_tests;
