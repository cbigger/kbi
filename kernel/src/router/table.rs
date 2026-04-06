use std::collections::HashMap;

use serde_json::Value;

/// A tool definition as received from a backend server's `tools/list` response.
#[derive(Debug, Clone)]
pub struct ToolEntry {
    /// The tool's local name (without namespace prefix).
    pub name: String,
    /// Full tool schema as returned by the server.
    pub schema: Value,
    /// Which server owns this tool.
    pub server: String,
}

/// A resource definition from a server's `resources/list` response.
#[derive(Debug, Clone)]
pub struct ResourceEntry {
    pub uri: String,
    pub schema: Value,
    pub server: String,
}

/// A prompt definition from a server's `prompts/list` response.
#[derive(Debug, Clone)]
pub struct PromptEntry {
    pub name: String,
    pub schema: Value,
    pub server: String,
}

/// The routing table maps names to their owning server.
///
/// Populated during boot (for system servers) and at install time (for user servers).
/// Updated when a server sends `tools/list_changed`.
pub struct RoutingTable {
    separator: String,

    /// Namespaced tool name → entry. Key is "server/tool".
    tools: HashMap<String, ToolEntry>,

    /// Resource URI → entry.
    resources: HashMap<String, ResourceEntry>,

    /// Namespaced prompt name → entry. Key is "server/prompt".
    prompts: HashMap<String, PromptEntry>,

    /// Server name → list of local tool names owned by that server.
    server_tools: HashMap<String, Vec<String>>,
}

impl RoutingTable {
    pub fn new(separator: String) -> Self {
        Self {
            separator,
            tools: HashMap::new(),
            resources: HashMap::new(),
            prompts: HashMap::new(),
            server_tools: HashMap::new(),
        }
    }

    /// Register tools from a server's `tools/list` response.
    ///
    /// Replaces any previously registered tools for this server.
    pub fn register_tools(&mut self, server: &str, tools: Vec<Value>) {
        // Remove old tools for this server.
        if let Some(old_names) = self.server_tools.remove(server) {
            for name in &old_names {
                let key = format!("{}{}{}", server, self.separator, name);
                self.tools.remove(&key);
            }
        }

        let mut local_names = Vec::with_capacity(tools.len());

        for tool_schema in tools {
            let name = tool_schema
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_string();

            let key = format!("{}{}{}", server, self.separator, name);
            local_names.push(name.clone());

            self.tools.insert(
                key,
                ToolEntry {
                    name,
                    schema: tool_schema,
                    server: server.to_string(),
                },
            );
        }

        self.server_tools.insert(server.to_string(), local_names);
    }

    /// Register resources from a server's `resources/list` response.
    pub fn register_resources(&mut self, server: &str, resources: Vec<Value>) {
        // Remove old resources for this server.
        self.resources.retain(|_, v| v.server != server);

        for res_schema in resources {
            let uri = res_schema
                .get("uri")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            self.resources.insert(
                uri.clone(),
                ResourceEntry {
                    uri,
                    schema: res_schema,
                    server: server.to_string(),
                },
            );
        }
    }

    /// Register prompts from a server's `prompts/list` response.
    pub fn register_prompts(&mut self, server: &str, prompts: Vec<Value>) {
        self.prompts
            .retain(|_, v| v.server != server);

        for prompt_schema in prompts {
            let name = prompt_schema
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_string();

            let key = format!("{}{}{}", server, self.separator, name);

            self.prompts.insert(
                key,
                PromptEntry {
                    name,
                    schema: prompt_schema,
                    server: server.to_string(),
                },
            );
        }
    }

    /// Look up which server handles a namespaced tool name.
    pub fn resolve_tool(&self, namespaced_name: &str) -> Option<&ToolEntry> {
        self.tools.get(namespaced_name)
    }

    /// Look up which server handles a resource URI.
    pub fn resolve_resource(&self, uri: &str) -> Option<&ResourceEntry> {
        self.resources.get(uri)
    }

    /// Look up which server handles a namespaced prompt name.
    pub fn resolve_prompt(&self, namespaced_name: &str) -> Option<&PromptEntry> {
        self.prompts.get(namespaced_name)
    }

    /// Get all tools for a specific server (with their full schemas).
    pub fn tools_for_server(&self, server: &str) -> Vec<&ToolEntry> {
        self.tools
            .values()
            .filter(|e| e.server == server)
            .collect()
    }

    /// Get all registered tools across all servers.
    pub fn all_tools(&self) -> impl Iterator<Item = (&String, &ToolEntry)> {
        self.tools.iter()
    }

    /// Get all registered resources.
    pub fn all_resources(&self) -> impl Iterator<Item = (&String, &ResourceEntry)> {
        self.resources.iter()
    }

    /// Get all registered prompts.
    pub fn all_prompts(&self) -> impl Iterator<Item = (&String, &PromptEntry)> {
        self.prompts.iter()
    }

    /// List all server names that have registered tools.
    pub fn server_names(&self) -> Vec<&String> {
        self.server_tools.keys().collect()
    }

    /// Remove all entries for a server (on uninstall or disconnect).
    pub fn remove_server(&mut self, server: &str) {
        self.server_tools.remove(server);
        self.tools.retain(|_, v| v.server != server);
        self.resources.retain(|_, v| v.server != server);
        self.prompts.retain(|_, v| v.server != server);
    }

    pub fn separator(&self) -> &str {
        &self.separator
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn register_and_resolve_tools() {
        let mut table = RoutingTable::new("/".into());
        table.register_tools(
            "postgres",
            vec![
                json!({"name": "query", "description": "Run SQL"}),
                json!({"name": "list_tables", "description": "List tables"}),
            ],
        );

        let entry = table.resolve_tool("postgres/query").unwrap();
        assert_eq!(entry.name, "query");
        assert_eq!(entry.server, "postgres");

        assert!(table.resolve_tool("postgres/list_tables").is_some());
        assert!(table.resolve_tool("github/query").is_none());
    }

    #[test]
    fn re_register_replaces_tools() {
        let mut table = RoutingTable::new("/".into());
        table.register_tools("pg", vec![json!({"name": "old_tool"})]);
        assert!(table.resolve_tool("pg/old_tool").is_some());

        table.register_tools("pg", vec![json!({"name": "new_tool"})]);
        assert!(table.resolve_tool("pg/old_tool").is_none());
        assert!(table.resolve_tool("pg/new_tool").is_some());
    }

    #[test]
    fn remove_server() {
        let mut table = RoutingTable::new("/".into());
        table.register_tools("pg", vec![json!({"name": "query"})]);
        table.register_resources("pg", vec![json!({"uri": "pg://tables"})]);

        table.remove_server("pg");
        assert!(table.resolve_tool("pg/query").is_none());
        assert!(table.resolve_resource("pg://tables").is_none());
    }
}
