use serde_json::{json, Value};

const SKILL_MD: &str = include_str!("skill.md");

/// Return MCP resource definitions for the policy server.
pub fn resource_definitions() -> Vec<Value> {
    vec![
        json!({
            "uri": "skill://policy/SKILL.md",
            "name": "Policy Server Skill Guide",
            "mimeType": "text/markdown",
            "description": "Usage guide and tool reference for the KBI policy server.",
        }),
        json!({
            "uri": "policy://audit",
            "name": "Policy Audit Log",
            "mimeType": "text/plain",
            "description": "Recent policy decision audit log entries.",
        }),
    ]
}

/// Read a resource by URI.
pub fn read_resource(uri: &str) -> Option<String> {
    match uri {
        "skill://policy/SKILL.md" => Some(SKILL_MD.to_string()),
        _ => None,
    }
}
