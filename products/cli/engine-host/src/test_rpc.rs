//! In-process request and response collection for workbench integration tests.
use crate::{EventSink, Server};
use jeeves_protocol::{ErrorObject, JsonRpcMessage, JsonRpcRequest, codes};
use serde_json::Value;

pub async fn handle(server: &Server, request: JsonRpcRequest, sink: EventSink) {
    let route = async {
        crate::workbench_rpc::route(
            server,
            &request.method,
            request.params.as_ref(),
            &request.id,
            &sink,
            server.host.extension.as_ref(),
        )
        .await?
        .ok_or_else(|| {
            ErrorObject::new(
                codes::METHOD_NOT_FOUND,
                format!("unknown method '{}'", request.method),
            )
        })
    };
    if let Some(message) = jeeves_runtime::rpc::respond(request.id.clone(), route).await {
        sink.response(message);
    }
}

pub async fn rpc(server: &Server, method: &str, params: Value) -> Result<Value, String> {
    let (sink, mut receiver) = EventSink::channel();
    crate::handle(
        server,
        jeeves_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: jeeves_protocol::RequestId::Number(1),
            method: method.into(),
            params: Some(params),
        },
        sink,
    )
    .await;
    while let Some(frame) = receiver.recv().await {
        match frame {
            crate::Frame::Response(JsonRpcMessage::Response(response)) => {
                return Ok(response.result);
            }
            crate::Frame::Response(JsonRpcMessage::Error(error)) => {
                return Err(error.error.message);
            }
            _ => (),
        }
    }
    Err("No RPC response".into())
}
