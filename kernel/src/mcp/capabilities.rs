use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::boot::sequence::TierConfig;
use crate::old_router::table::RoutingTable;

/// Capabilities the kernel advertises to agents (as an MCP server).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerCapabilities {
    #[serde(default)]
    pub tools: Option<ToolsCapability>,
    #[serde(default)]
    pub resources: Option<ResourcesCapability>,
    #[serde(default)]
    pub prompts: Option<PromptsCapability>,
    #[serde(default)]
    pub logging: Option<Value>,
    #[serde(default)]
    pub sampling: Option<Value>,
    #[serde(default)]
    pub elicitation: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolsCapability {
    #[serde(default)]
    pub list_changed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourcesCapability {
    #[serde(default)]
    pub subscribe: bool,
    #[serde(default)]
    pub list_changed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptsCapability {
    #[serde(default)]
    pub list_changed: bool,
}

/// Capabilities the kernel advertises to connecting agents.
///
/// The kernel presents itself as a full MCP server with all capability categories
/// enabled, since it aggregates capabilities from all backend servers.
pub fn kernel_server_capabilities() -> Value {
    json!({
        "tools": { "listChanged": true },
        "resources": { "subscribe": true, "listChanged": true },
        "prompts": { "listChanged": true },
        "logging": {},
    })
}

/// Capabilities the kernel declares when connecting to backend servers as a client.
///
/// The kernel supports sampling relay (forwarding to the agent) and roots.
pub fn kernel_client_capabilities() -> Value {
    json!({
        "sampling": {},
        "elicitation": {},
        "roots": { "listChanged": true },
    })
}

/// Build the `initialize` result payload the kernel sends to agents.
pub fn initialize_result() -> Value {
    json!({
        "protocolVersion": super::protocol::MCP_PROTOCOL_VERSION,
        "capabilities": kernel_server_capabilities(),
        "serverInfo": {
            "name": "kbi-kernel",
            "version": env!("CARGO_PKG_VERSION"),
        },
    })
}

/// Build the `initialize` result with an `instructions` field describing the
/// agent's available namespaces and the tier discovery model.
///
/// The `instructions` field is part of the MCP spec — the client decides how
/// (or whether) to use this metadata.
pub fn initialize_result_with_instructions(instructions: &str) -> Value {
    json!({
        "protocolVersion": super::protocol::MCP_PROTOCOL_VERSION,
        "capabilities": kernel_server_capabilities(),
        "serverInfo": {
            "name": "kbi-kernel",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": instructions,
    })
}

/// Build the `initialize` request payload the kernel sends to servers.
pub fn initialize_request() -> Value {
    json!({
        "protocolVersion": super::protocol::MCP_PROTOCOL_VERSION,
        "capabilities": kernel_client_capabilities(),
        "clientInfo": {
            "name": "kbi-kernel",
            "version": env!("CARGO_PKG_VERSION"),
        },
    })
}

/// Generate structured metadata describing the agent's namespace visibility.
///
/// This is included in the MCP `instructions` field at initialize time.
/// It describes which tool namespaces are directly available (tier 1) and which
/// are discoverable via meta-tools (tier 2). The client is responsible for how
/// it uses this information.
pub fn generate_instructions(
    table: &RoutingTable,
    tier_config: Option<&TierConfig>,
    agent_username: Option<&str>,
    permitted_servers: &HashSet<String>,
) -> String {
    let mut tier1_namespaces: Vec<(String, usize)> = Vec::new();
    let mut tier2_namespaces: Vec<String> = Vec::new();

    for server_name in table.server_names() {
        if !permitted_servers.contains(server_name.as_str()) {
            continue;
        }

        let tool_count = table.tools_for_server(server_name).len();

        let is_tier1 = match tier_config {
            Some(tc) => tc.is_tier1(server_name, agent_username),
            None => true, // No tier config = all visible.
        };

        if is_tier1 {
            tier1_namespaces.push((server_name.clone(), tool_count));
        } else {
            tier2_namespaces.push(server_name.clone());
        }
    }

    tier1_namespaces.sort_by(|a, b| a.0.cmp(&b.0));
    tier2_namespaces.sort();

    let mut lines = Vec::new();

    lines.push("KBI Platform — available namespaces:".to_string());
    lines.push(String::new());

    if !tier1_namespaces.is_empty() {
        lines.push("Tier 1 (tools listed in tools/list):".to_string());
        for (name, count) in &tier1_namespaces {
            lines.push(format!("  {name} ({count} tools)"));
        }
    }

    if !tier2_namespaces.is_empty() {
        if !tier1_namespaces.is_empty() {
            lines.push(String::new());
        }
        lines.push(
            "Tier 2 (use list_namespace_tools to discover, read_skill for docs):".to_string(),
        );
        for name in &tier2_namespaces {
            lines.push(format!("  {name}"));
        }
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::old_router::table::RoutingTable;
    use serde_json::json;

    #[test]
    fn initialize_result_has_required_fields() {
        let result = initialize_result();
        assert!(result.get("protocolVersion").is_some());
        assert!(result.get("capabilities").is_some());
        assert!(result.get("serverInfo").is_some());
        assert!(result.get("instructions").is_none());
    }

    #[test]
    fn initialize_result_with_instructions_includes_field() {
        let result = initialize_result_with_instructions("test instructions");
        assert_eq!(
            result["instructions"].as_str().unwrap(),
            "test instructions"
        );
        assert!(result.get("protocolVersion").is_some());
    }

    #[test]
    fn generate_instructions_with_tiers() {
        let mut table = RoutingTable::new("/".into());
        table.register_tools(
            "core-fs",
            vec![json!({"name": "read_file"}), json!({"name": "write_file"})],
        );
        table.register_tools("postgres", vec![json!({"name": "query"})]);

        let tier_config = TierConfig {
            tier1: vec!["core-fs".into()],
            tier2: Some("all_others".into()),
            agent_overrides: Default::default(),
        };

        let permitted: HashSet<String> = ["core-fs", "postgres"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let text = generate_instructions(&table, Some(&tier_config), None, &permitted);

        assert!(text.contains("core-fs (2 tools)"));
        assert!(text.contains("postgres"));
        assert!(text.contains("Tier 1"));
        assert!(text.contains("Tier 2"));
    }
}
