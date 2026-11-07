//! Minimal JSON-RPC 2.0 values used by the helper.

use serde_json::{json, Value};
use thiserror::Error;

/// A JSON-RPC error object.
#[derive(Debug, Clone, PartialEq, Error)]
#[error("JSON-RPC error {code}: {message}")]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        RpcError {
            code,
            message: message.into(),
            data: None,
        }
    }
    pub fn parse_error(message: impl Into<String>) -> Self {
        Self::new(-32700, message)
    }
    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(-32600, message)
    }
    pub fn method_not_found(method: &str) -> Self {
        Self::new(-32601, format!("method not found: {method}"))
    }
    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(-32602, message)
    }
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(-32603, message)
    }
    /// The session closed before a response arrived.
    pub fn session_closed() -> Self {
        Self::new(-32000, "session closed")
    }
    /// The request was cancelled by the peer.
    pub fn cancelled() -> Self {
        Self::new(-32800, "request cancelled")
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut e = json!({ "code": self.code, "message": self.message });
        if let Some(d) = &self.data {
            e["data"] = d.clone();
        }
        e
    }

    pub(crate) fn from_value(v: &Value) -> Self {
        RpcError {
            code: v.get("code").and_then(Value::as_i64).unwrap_or(-32603),
            message: v
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown error")
                .to_string(),
            data: v.get("data").cloned(),
        }
    }
}

pub(crate) fn response(id: Value, result: Result<Value, RpcError>) -> Value {
    match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err(e) => json!({ "jsonrpc": "2.0", "id": id, "error": e.to_value() }),
    }
}

pub(crate) fn request(id: Value, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

pub(crate) fn notification(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

/// Classification of an incoming message.
pub(crate) enum Incoming {
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
    Response {
        id: Value,
        result: Result<Value, RpcError>,
    },
    Invalid {
        id: Value,
        reason: String,
    },
}

pub(crate) fn classify(v: Value) -> Incoming {
    let Value::Object(mut obj) = v else {
        return Incoming::Invalid {
            id: Value::Null,
            reason: "message is not a JSON object".into(),
        };
    };
    let id = obj.remove("id");
    let method = obj.remove("method");
    let params = obj.remove("params").unwrap_or(Value::Null);
    match (id, method) {
        (Some(id), Some(Value::String(method))) => Incoming::Request { id, method, params },
        (None, Some(Value::String(method))) => Incoming::Notification { method, params },
        (Some(id), None) => {
            if let Some(err) = obj.get("error") {
                Incoming::Response {
                    id,
                    result: Err(RpcError::from_value(err)),
                }
            } else if let Some(res) = obj.remove("result") {
                Incoming::Response {
                    id,
                    result: Ok(res),
                }
            } else {
                Incoming::Invalid {
                    id,
                    reason: "response has neither result nor error".into(),
                }
            }
        }
        (id, _) => Incoming::Invalid {
            id: id.unwrap_or(Value::Null),
            reason: "invalid message".into(),
        },
    }
}
