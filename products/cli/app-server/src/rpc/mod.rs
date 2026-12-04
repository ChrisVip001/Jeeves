//! Compose the shared workbench RPC with this build's assistant entry points.
#[cfg(feature = "assistant")]
use jeeves_assistant::{DefaultAssistant as Product, interaction};
use jeeves_engine_host::{EventSink, Server, host::EventOutlet, workbench_rpc};
#[cfg(not(feature = "assistant"))]
use jeeves_engine_host::{NoopAssistant as Product, headless as interaction};
use jeeves_protocol::errors::internal;
use jeeves_protocol::{
    ErrorObject, JsonRpcRequest, RequestId, codes, methods, parse_params as parse,
};
use jeeves_runtime::rpc::Outcome;
use serde_json::Value;
use workbench_rpc::respond;
#[cfg(feature = "assistant")]
mod responsibility;

/// Handle one request. **A response is always sent out**: business errors go through JSON-RPC's
/// error object; they neither exit the process nor leave the client waiting until timeout.
pub async fn handle(server: &Server, request: JsonRpcRequest, sink: EventSink) {
    let id = request.id;
    let route = dispatch(server, &request.method, request.params.as_ref(), &id, &sink);
    if let Some(message) = jeeves_runtime::rpc::respond(id.clone(), route).await {
        sink.response(message);
    }
}

async fn dispatch(
    server: &Server,
    method: &str,
    params: Option<&Value>,
    request_id: &RequestId,
    sink: &dyn EventOutlet,
) -> Result<Outcome, ErrorObject> {
    if let Some(outcome) =
        workbench_rpc::route(server, method, params, request_id, sink, &Product).await?
    {
        return Ok(outcome);
    }
    match method {
        methods::INTERACTION_START => {
            let p: jeeves_protocol::InteractionStartParams = parse(params, method)?;
            interaction::start(server, p, request_id.clone(), sink).await?;
            Ok(Outcome::SelfSent)
        }
        methods::SCHEDULE_ACKNOWLEDGE => {
            let p: jeeves_protocol::ScheduleNameParams = parse(params, method)?;
            let acknowledged = crate::acknowledge_schedule(server, &p.name)
                .await
                .map_err(internal)?;
            respond(jeeves_protocol::ScheduleAcknowledgeResponse { acknowledged })
        }
        methods::SCHEDULE_HISTORY => {
            let p: jeeves_protocol::ScheduleNameParams = parse(params, method)?;
            let rows = jeeves_state::schedule_completions::history(
                &server.home().join("state.db"),
                &p.name,
            )
            .await
            .map_err(internal)?;
            respond(jeeves_protocol::ScheduleHistoryResponse {
                entries: rows
                    .into_iter()
                    .map(|row| jeeves_protocol::ScheduleHistoryEntry {
                        kind: row.kind,
                        occurrence: row.occurrence,
                        status: row.status,
                        detail: row.detail,
                        duplicates: row.duplicates,
                    })
                    .collect(),
            })
        }
        _ => {
            #[cfg(feature = "assistant")]
            if let Some(result) = responsibility::route(server, method, params).await? {
                return Ok(result);
            }
            Err(ErrorObject::new(
                codes::METHOD_NOT_FOUND,
                format!("unknown method '{method}'"),
            ))
        }
    }
}

#[cfg(test)]
mod dispatch_tests;
