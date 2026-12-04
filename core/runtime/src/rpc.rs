//! JSON-RPC request lifecycle shared by hosts. Product routes supply typed method results.
use jeeves_protocol::{
    ErrorObject, JSONRPC_VERSION, JsonRpcError, JsonRpcMessage, JsonRpcResponse, RequestId,
};

pub enum Outcome {
    Value(serde_json::Value),
    SelfSent,
}

pub async fn respond(
    id: RequestId,
    route: impl std::future::Future<Output = Result<Outcome, ErrorObject>>,
) -> Option<JsonRpcMessage> {
    match route.await {
        Ok(Outcome::Value(result)) => Some(JsonRpcMessage::Response(JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.into(),
            id,
            result,
        })),
        Ok(Outcome::SelfSent) => None,
        Err(error) => Some(JsonRpcMessage::Error(JsonRpcError {
            jsonrpc: JSONRPC_VERSION.into(),
            id: Some(id),
            error,
        })),
    }
}
