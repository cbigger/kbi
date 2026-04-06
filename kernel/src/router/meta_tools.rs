use serde_json::{json, Value};

use crate::jsonrpc::types::{Request, Response, RpcError};

use super::dispatch::{META_TOOL_LIST_NAMESPACE, META_TOOL_READ_SKILL};
use super::table::RoutingTable;

/// Handle the `list_namespace_tools` meta-tool.
///
/// Returns full tool schemas for all tools in a given server namespace.
/// This is how agents discover Tier 2 tools on demand.
pub fn handle_list_namespace_tools(request: &Request, table: &RoutingTable) -> Response {
    let namespace = request
        .params
        .as_ref()
        .and_then(|p| p.get("arguments"))
        .and_then(|a| a.get("namespace"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    if namespace.is_empty() {
        return Response::error(
            request.id.clone(),
            RpcError::invalid_params("missing required argument: namespace"),
        );
    }

    let tools = table.tools_for_server(namespace);

    if tools.is_empty() {
        return Response::error(
            request.id.clone(),
            RpcError::invalid_params(format!("unknown namespace: {namespace}")),
        );
    }

    let sep = table.separator();
    let tool_list: Vec<Value> = tools
        .into_iter()
        .map(|entry| {
            let mut schema = entry.schema.clone();
            // Return with namespaced names so the agent can call them directly.
            if let Some(obj) = schema.as_object_mut() {
                let namespaced = format!("{namespace}{sep}{}", entry.name);
                obj.insert("name".into(), Value::String(namespaced));
            }
            schema
        })
        .collect();

    Response::success(
        request.id.clone(),
        json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&tool_list).unwrap_or_default(),
            }]
        }),
    )
}

/// Build the tool definitions for the two kernel meta-tools.
pub fn meta_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": META_TOOL_LIST_NAMESPACE,
            "description": "List all tools available in a server namespace with their full schemas.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "namespace": {
                        "type": "string",
                        "description": "Server namespace to list tools for (e.g. 'postgres', 'github')."
                    }
                },
                "required": ["namespace"]
            }
        }),
        json!({
            "name": META_TOOL_READ_SKILL,
            "description": "Read the SKILL.md documentation for a server namespace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "namespace": {
                        "type": "string",
                        "description": "Server namespace to read skill documentation for."
                    }
                },
                "required": ["namespace"]
            }
        }),
    ]
}
