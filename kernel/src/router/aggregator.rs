use serde_json::{json, Value};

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

/// Build a merged `resources/list` response.
pub fn aggregate_resources(table: &RoutingTable) -> Value {
    let mut resources: Vec<Value> = table
        .all_resources()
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
    let mut prompts: Vec<Value> = Vec::new();

    for (namespaced_name, entry) in table.all_prompts() {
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
