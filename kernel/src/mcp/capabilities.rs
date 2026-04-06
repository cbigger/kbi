use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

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
