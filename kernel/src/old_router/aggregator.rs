use std::collections::HashSet;

use serde_json::{json, Value};

use crate::boot::sequence::TierConfig;

use super::table::RoutingTable;

/// Build a merged `tools/list` response from the routing table.
///
/// Each tool is returned with its namespace prefix and full schema.
/// This is what agents see when they call `tools/list`.
pub fn aggregate_tools(table: &RoutingTable) -> Value {
    let mut tools: Vec<Value> = Vec::new();

    for (namespaced_name, entry) in table.all_tools() {
        let mut schema = entry.schema.clone();
        // Overwrite the name with the namespaced version.
        if let Some(obj) = schema.as_object_mut() {
            obj.insert("name".into(), Value::String(namespaced_name.clone()));
        }
        tools.push(schema);
    }

    // Sort for deterministic output.
    tools.sort_by(|a, b| {
        let na = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let nb = b.get("name").and_then(|v| v.as_str()).unwrap_or("");
        na.cmp(nb)
    });

    json!({ "tools": tools })
}

/// Build a tier-filtered `tools/list` response for a specific agent.
///
/// Only includes tools from servers the agent is permitted to access.
/// When tier config is present, only tier 1 tools are listed directly;
/// tier 2 tools are discoverable via the `list_namespace_tools` meta-tool.
pub fn aggregate_tools_for_agent(
    table: &RoutingTable,
    tier_config: Option<&TierConfig>,
    agent_username: Option<&str>,
    permitted_servers: &HashSet<String>,
) -> Value {
    let mut tools: Vec<Value> = Vec::new();

    for (namespaced_name, entry) in table.all_tools() {
        // Skip servers the agent cannot access.
        if !permitted_servers.contains(&entry.server) {
            continue;
        }

        // If tier config exists, only include tier 1 tools directly.
        if let Some(tc) = tier_config {
            if !tc.is_tier1(&entry.server, agent_username) {
                continue;
            }
        }

        let mut schema = entry.schema.clone();
        if let Some(obj) = schema.as_object_mut() {
            obj.insert("name".into(), Value::String(namespaced_name.clone()));
        }
        tools.push(schema);
    }

    tools.sort_by(|a, b| {
        let na = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let nb = b.get("name").and_then(|v| v.as_str()).unwrap_or("");
        na.cmp(nb)
    });

    json!({ "tools": tools })
}

/// Build a merged `resources/list` response, filtered by permitted servers.
pub fn aggregate_resources(table: &RoutingTable) -> Value {
    aggregate_resources_for_agent(table, &HashSet::new(), true)
}

/// Build a filtered `resources/list` response for a specific agent.
///
/// When `allow_all` is true, no filtering is applied (backward compat).
pub fn aggregate_resources_for_agent(
    table: &RoutingTable,
    permitted_servers: &HashSet<String>,
    allow_all: bool,
) -> Value {
    let mut resources: Vec<Value> = table
        .all_resources()
        .filter(|(_, entry)| allow_all || permitted_servers.contains(&entry.server))
        .map(|(_, entry)| entry.schema.clone())
        .collect();

    resources.sort_by(|a, b| {
        let ua = a.get("uri").and_then(|v| v.as_str()).unwrap_or("");
        let ub = b.get("uri").and_then(|v| v.as_str()).unwrap_or("");
        ua.cmp(ub)
    });

    json!({ "resources": resources })
}

/// Build a merged `prompts/list` response.
pub fn aggregate_prompts(table: &RoutingTable) -> Value {
    aggregate_prompts_for_agent(table, &HashSet::new(), true)
}

/// Build a filtered `prompts/list` response for a specific agent.
pub fn aggregate_prompts_for_agent(
    table: &RoutingTable,
    permitted_servers: &HashSet<String>,
    allow_all: bool,
) -> Value {
    let mut prompts: Vec<Value> = Vec::new();

    for (namespaced_name, entry) in table.all_prompts() {
        if !allow_all && !permitted_servers.contains(&entry.server) {
            continue;
        }
        let mut schema = entry.schema.clone();
        if let Some(obj) = schema.as_object_mut() {
            obj.insert("name".into(), Value::String(namespaced_name.clone()));
        }
        prompts.push(schema);
    }

    prompts.sort_by(|a, b| {
        let na = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let nb = b.get("name").and_then(|v| v.as_str()).unwrap_or("");
        na.cmp(nb)
    });

    json!({ "prompts": prompts })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::old_router::table::RoutingTable;
    use serde_json::json;

    fn make_table() -> RoutingTable {
        let mut table = RoutingTable::new("/".into());
        table.register_tools(
            "core-fs",
            vec![json!({"name": "read_file"}), json!({"name": "write_file"})],
        );
        table.register_tools(
            "postgres",
            vec![json!({"name": "query"}), json!({"name": "list_tables"})],
        );
        table.register_tools("github", vec![json!({"name": "create_pr"})]);
        table
    }

    #[test]
    fn aggregate_all_tools_no_filter() {
        let table = make_table();
        let result = aggregate_tools(&table);
        let tools = result["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 5);
    }

    #[test]
    fn aggregate_tools_filtered_by_permission() {
        let table = make_table();
        let permitted: HashSet<String> = ["core-fs", "postgres"]
            .iter()
            .map(|s| s.to_string())
            .collect();

        let result = aggregate_tools_for_agent(&table, None, None, &permitted);
        let tools = result["tools"].as_array().unwrap();
        // Should include core-fs (2) + postgres (2) = 4, not github (1).
        assert_eq!(tools.len(), 4);
        for tool in tools {
            let name = tool["name"].as_str().unwrap();
            assert!(!name.starts_with("github/"));
        }
    }

    #[test]
    fn aggregate_tools_tier_filtering() {
        let table = make_table();
        let permitted: HashSet<String> = ["core-fs", "postgres", "github"]
            .iter()
            .map(|s| s.to_string())
            .collect();

        let tier_config = TierConfig {
            tier1: vec!["core-fs".into()],
            tier2: Some("all_others".into()),
            agent_overrides: Default::default(),
        };

        let result = aggregate_tools_for_agent(&table, Some(&tier_config), None, &permitted);
        let tools = result["tools"].as_array().unwrap();
        // Only core-fs tools (tier 1): 2 tools.
        assert_eq!(tools.len(), 2);
        for tool in tools {
            let name = tool["name"].as_str().unwrap();
            assert!(name.starts_with("core-fs/"));
        }
    }

    #[test]
    fn aggregate_tools_tier_with_agent_override() {
        let table = make_table();
        let permitted: HashSet<String> = ["core-fs", "postgres", "github"]
            .iter()
            .map(|s| s.to_string())
            .collect();

        let mut overrides = std::collections::HashMap::new();
        overrides.insert(
            "agent-claude-work".into(),
            crate::boot::sequence::AgentTierOverride {
                tier1_additions: vec!["postgres".into()],
            },
        );

        let tier_config = TierConfig {
            tier1: vec!["core-fs".into()],
            tier2: Some("all_others".into()),
            agent_overrides: overrides,
        };

        let result = aggregate_tools_for_agent(
            &table,
            Some(&tier_config),
            Some("agent-claude-work"),
            &permitted,
        );
        let tools = result["tools"].as_array().unwrap();
        // core-fs (2) + postgres (2) = 4. github is tier 2 for this agent.
        assert_eq!(tools.len(), 4);
    }
}
