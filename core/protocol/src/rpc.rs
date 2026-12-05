//! JSON-RPC 2.0 envelope.
//!
//! The app-server speaks JSON-RPC over stdio: the Rust process owns loop /
//! memory / tools / state.db; every frontend (CLI, dashboard, TS gateway, Python
//! SDK) is its client, so state.db lives in one process — cross-thread SQLite issues vanish.

use serde::{Deserialize, Serialize};

use crate::{JsonSchema, TS};

pub const JSONRPC_VERSION: &str = "2.0";

/// Request id: JSON-RPC allows a number or a string.
///
/// The number arm is `i32`, not `u64`: ts-rs maps `u64` to TypeScript `bigint`,
/// while `JSON.parse` yields `number` — the client receives `1` typed as
/// `bigint`: the kind of bug that never errors but only fails at runtime. Only `i32`
/// crosses language boundaries — the same rule as v2.rs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(untagged)]
#[ts(export_to = "v2/")]
pub enum RequestId {
    Number(i32),
    String(String),
}

#[crate::wire]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: RequestId,
    /// Shaped like `turn/start`, `<resource>/<method>`, resource in singular.
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    #[ts(type = "unknown")]
    pub params: Option<serde_json::Value>,
}

#[crate::wire]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: RequestId,
    /// The concrete shape depends on method; decoders narrow it to the matching `*Response` type themselves.
    #[ts(type = "unknown")]
    pub result: serde_json::Value,
}

#[crate::wire]
pub struct JsonRpcError {
    pub jsonrpc: String,
    /// null when the id cannot be parsed (e.g. the request itself is bad JSON).
    pub id: Option<RequestId>,
    pub error: ErrorObject,
}

#[crate::wire]
pub struct ErrorObject {
    pub code: i32,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    #[ts(type = "unknown")]
    pub data: Option<serde_json::Value>,
}

impl ErrorObject {
    pub fn new(code: i32, message: String) -> Self {
        Self {
            code,
            message,
            data: None,
        }
    }
}

/// Decode RPC parameters, treating absent optional parameters as an empty object.
pub fn parse_params<T: serde::de::DeserializeOwned>(
    params: Option<&serde_json::Value>,
    method: &str,
) -> Result<T, ErrorObject> {
    let empty = serde_json::Value::Object(Default::default());
    T::deserialize(params.unwrap_or(&empty))
        .map_err(|e| errors::invalid(format!("{method} got bad parameters: {e}")))
}

pub fn narrow(value: i64) -> i32 {
    value.clamp(0, i32::MAX as i64) as i32
}

pub mod errors {
    use super::{ErrorObject, codes};

    pub fn invalid(message: impl ToString) -> ErrorObject {
        ErrorObject::new(codes::INVALID_PARAMS, message.to_string())
    }

    pub fn internal(error: impl std::fmt::Display) -> ErrorObject {
        ErrorObject::new(codes::INTERNAL_ERROR, error.to_string())
    }
}

/// Server-initiated push (on SSE / stdio this is simply frame after frame of events).
#[crate::wire]
pub struct JsonRpcNotification {
    pub jsonrpc: String,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    #[ts(type = "unknown")]
    pub params: Option<serde_json::Value>,
}

/// Any frame the server sends back: a response or an error.
#[derive(Debug, Clone, Serialize, Deserialize, TS, JsonSchema)]
#[serde(untagged)]
#[ts(export_to = "v2/")]
pub enum JsonRpcMessage {
    Response(JsonRpcResponse),
    Error(JsonRpcError),
}

/// The standard error codes, plus Jeeves's own range.
pub mod codes {
    wire_constants! {
        i32;
        PARSE_ERROR = -32700;
        INVALID_REQUEST = -32600;
        METHOD_NOT_FOUND = -32601;
        INVALID_PARAMS = -32602;
        INTERNAL_ERROR = -32603;
        /// Model / provider failure (invalid key, rate limit, unknown model…)
        PROVIDER_ERROR = -32000;
        /// Tool execution failed; the error goes back to the model as text, without aborting the turn.
        TOOL_ERROR = -32001;
        /// The method exists in the protocol but is not implemented yet. Deliberately
        /// distinct from METHOD_NOT_FOUND: "not built yet" and "you typo'd it" differ completely.
        NOT_IMPLEMENTED = -32002;
        /// One turn per session at a time (0.16). The message carries the turn that holds the
        /// session, because that is the only part of the answer the caller can act on.
        SESSION_BUSY = -32003;
    }
}
