use serde_json::Value;

use crate::jsonrpc::types::{Message, Request, Response, RpcError};
use crate::mcp::protocol;

use super::namespace;
use super::table::RoutingTable;

/// The result of classifying and resolving where a message should go.
#[derive(Debug)]
pub enum DispatchAction {
    /// Forward to a backend server. Contains the server name and the request
    /// with the namespace stripped from tool/resource/prompt names.
    ForwardToServer {
        server: String,
        request: Request,
    },

    /// This is a meta-tool handled by the kernel itself.
    HandleMetaTool {
        tool_name: String,
        request: Request,
    },

    /// This is a `tools/list` request — the kernel aggregates from all servers.
    AggregateToolsList {
        request: Request,
    },

    /// This is a `resources/list` request — aggregate from all servers.
    AggregateResourcesList {
        request: Request,
    },

    /// This is a `prompts/list` request — aggregate from all servers.
    AggregatePromptsList {
        request: Request,
    },

    /// This is an `initialize` request from an agent.
    Initialize {
        request: Request,
    },

    /// This is a `ping` — respond immediately.
    Ping {
        request: Request,
    },

    /// Return an error response to the sender.
    Error {
        response: Response,
    },
}

/// The kernel-handled meta-tool names (not namespaced).
pub const META_TOOL_LIST_NAMESPACE: &str = "list_namespace_tools";
pub const META_TOOL_READ_SKILL: &str = "read_skill";

/// Classify an incoming agent request and determine where it should go.
pub fn dispatch_agent_request(
    request: Request,
    table: &RoutingTable,
) -> DispatchAction {
    let method = request.method.as_str();

    match method {
        protocol::METHOD_INITIALIZE => DispatchAction::Initialize { request },

        protocol::METHOD_PING => DispatchAction::Ping { request },

        protocol::METHOD_TOOLS_LIST => DispatchAction::AggregateToolsList { request },

        protocol::METHOD_RESOURCES_LIST => DispatchAction::AggregateResourcesList { request },

        protocol::METHOD_PROMPTS_LIST => DispatchAction::AggregatePromptsList { request },

        protocol::METHOD_TOOLS_CALL => dispatch_tool_call(request, table),

        protocol::METHOD_RESOURCES_READ
        | protocol::METHOD_RESOURCES_SUBSCRIBE
        | protocol::METHOD_RESOURCES_UNSUBSCRIBE => dispatch_resource_request(request, table),

        protocol::METHOD_PROMPTS_GET => dispatch_prompt_request(request, table),

        _ => {
            let resp = Response::error(
                request.id.clone(),
                RpcError::method_not_found(&request.method),
            );
            DispatchAction::Error { response: resp }
        }
    }
}

fn dispatch_tool_call(mut request: Request, table: &RoutingTable) -> DispatchAction {
    let tool_name = request
        .params
        .as_ref()
        .and_then(|p| p.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    // Check for kernel meta-tools first (not namespaced).
    if tool_name == META_TOOL_LIST_NAMESPACE || tool_name == META_TOOL_READ_SKILL {
        return DispatchAction::HandleMetaTool {
            tool_name: tool_name.to_string(),
            request,
        };
    }

    // Resolve the namespaced tool name to a server.
    let sep = table.separator();
    match table.resolve_tool(tool_name) {
        Some(entry) => {
            let server = entry.server.clone();
            let local_name = namespace::local_name(tool_name, sep)
                .unwrap_or(tool_name)
                .to_string();

            // Rewrite the tool name in params to strip the namespace.
            if let Some(params) = request.params.as_mut() {
                if let Some(obj) = params.as_object_mut() {
                    obj.insert("name".into(), Value::String(local_name));
                }
            }

            DispatchAction::ForwardToServer { server, request }
        }
        None => {
            let resp = Response::error(
                request.id.clone(),
                RpcError::method_not_found(format!("unknown tool: {tool_name}")),
            );
            DispatchAction::Error { response: resp }
        }
    }
}

fn dispatch_resource_request(request: Request, table: &RoutingTable) -> DispatchAction {
    let uri = request
        .params
        .as_ref()
        .and_then(|p| p.get("uri"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    match table.resolve_resource(uri) {
        Some(entry) => DispatchAction::ForwardToServer {
            server: entry.server.clone(),
            request,
        },
        None => {
            let resp = Response::error(
                request.id.clone(),
                RpcError::invalid_params(format!("unknown resource: {uri}")),
            );
            DispatchAction::Error { response: resp }
        }
    }
}

fn dispatch_prompt_request(mut request: Request, table: &RoutingTable) -> DispatchAction {
    let prompt_name = request
        .params
        .as_ref()
        .and_then(|p| p.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let sep = table.separator();
    match table.resolve_prompt(&prompt_name) {
        Some(entry) => {
            let server = entry.server.clone();
            let local_name = namespace::local_name(&prompt_name, sep)
                .unwrap_or(&prompt_name)
                .to_string();

            if let Some(params) = request.params.as_mut() {
                if let Some(obj) = params.as_object_mut() {
                    obj.insert("name".into(), Value::String(local_name));
                }
            }

            DispatchAction::ForwardToServer { server, request }
        }
        None => {
            let resp = Response::error(
                request.id.clone(),
                RpcError::invalid_params(format!("unknown prompt: {prompt_name}")),
            );
            DispatchAction::Error { response: resp }
        }
    }
}
