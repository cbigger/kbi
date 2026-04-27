//! Strip cross-service tools from a `sampling/createMessage` params object.
//!
//! The kernel's hard rule (arch doc Section 11, line 1157): sampling
//! responses can only invoke tools that belong to the originating server.
//! We enforce this by rewriting `params.tools[]` before forwarding to the
//! agent, dropping anything that doesn't look up to `originating_server`
//! in the routing table.

use serde_json::Value;

use crate::router::table::RoutingTable;

/// Filter the `tools` array in a sampling request's params in place.
///
/// Returns the number of tools that were removed. If `params.tools` is
/// missing or not an array, does nothing.
pub fn filter_tools(
    params: &mut Value,
    originating_server: &str,
    routing: &RoutingTable,
) -> usize {
    let tools_array = match params.get_mut("tools").and_then(|v| v.as_array_mut()) {
        Some(a) => a,
        None => return 0,
    };

    let before = tools_array.len();

    // Build a set of this server's tool names for fast lookup.
    let own_tools: std::collections::HashSet<String> = routing
        .tools_for_server(originating_server)
        .into_iter()
        .map(|t| t.name.clone())
        .collect();

    tools_array.retain(|tool| {
        let name = tool.get("name").and_then(|n| n.as_str()).unwrap_or("");
        // Accept either bare tool name ("analyze") or namespaced form
        // ("postgres/analyze") — both must point back to the originating
        // server.
        if let Some((ns, bare)) = name.split_once('/') {
            ns == originating_server && own_tools.contains(bare)
        } else {
            own_tools.contains(name)
        }
    });

    before - tools_array.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_routing() -> RoutingTable {
        let mut t = RoutingTable::new("/".into());
        t.register_tools(
            "postgres",
            vec![
                json!({"name": "query"}),
                json!({"name": "analyze"}),
            ],
        );
        t.register_tools(
            "slack",
            vec![
                json!({"name": "post_message"}),
            ],
        );
        t
    }

    #[test]
    fn strips_cross_service_tools() {
        let routing = make_routing();
        let mut params = json!({
            "tools": [
                {"name": "analyze"},
                {"name": "slack/post_message"},
                {"name": "unknown"},
            ]
        });
        let removed = filter_tools(&mut params, "postgres", &routing);
        assert_eq!(removed, 2);

        let remaining = params["tools"].as_array().unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0]["name"], "analyze");
    }

    #[test]
    fn accepts_own_namespaced_form() {
        let routing = make_routing();
        let mut params = json!({
            "tools": [
                {"name": "postgres/analyze"},
                {"name": "postgres/query"},
            ]
        });
        let removed = filter_tools(&mut params, "postgres", &routing);
        assert_eq!(removed, 0);
        assert_eq!(params["tools"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn empty_tools_array_preserved() {
        let routing = make_routing();
        let mut params = json!({"tools": []});
        let removed = filter_tools(&mut params, "postgres", &routing);
        assert_eq!(removed, 0);
        assert_eq!(params["tools"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn missing_tools_field_is_noop() {
        let routing = make_routing();
        let mut params = json!({"messages": []});
        let removed = filter_tools(&mut params, "postgres", &routing);
        assert_eq!(removed, 0);
        assert!(params.get("tools").is_none());
    }

    #[test]
    fn all_cross_service_results_in_empty_array() {
        let routing = make_routing();
        let mut params = json!({
            "tools": [
                {"name": "slack/post_message"},
                {"name": "github/issue"},
            ]
        });
        let removed = filter_tools(&mut params, "postgres", &routing);
        assert_eq!(removed, 2);
        assert_eq!(params["tools"].as_array().unwrap().len(), 0);
    }
}
