//! Errors the router returns to agents.

use serde_json::json;

use crate::jsonrpc::types::RpcError;

/// Server-defined JSON-RPC code for a request the agent is not permitted to make.
pub const PERMISSION_DENIED: i64 = -32003;

pub fn permission_denied(reason: &str) -> RpcError {
    RpcError {
        code: PERMISSION_DENIED,
        message: "permission denied".into(),
        data: Some(json!(reason)),
    }
}

/// MCP reports unknown tools as invalid parameters.
pub fn unknown_tool(name: &str) -> RpcError {
    RpcError::invalid_params(format!("unknown tool: {name}"))
}

/// The error sent to an agent whose request cannot reach its server.
pub fn unavailable(server: &str, reason: &str) -> RpcError {
    RpcError {
        code: -32603,
        message: format!("server {server} is unavailable"),
        data: Some(json!(reason)),
    }
}
