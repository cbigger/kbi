//! The routing table: wire names to the server and original name they stand
//! for (ADR-0013 d1, d10). The table is authoritative; splitting a wire name on
//! the separator is never used to route. Filled from server listings (step 4).

use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ToolRoute {
    pub server: String,
    /// The tool's name as the server knows it.
    pub original: String,
}

#[derive(Debug, Default)]
pub(super) struct RoutingTable {
    tools: HashMap<String, ToolRoute>,
}

impl RoutingTable {
    pub fn tool(&self, wire: &str) -> Option<&ToolRoute> {
        self.tools.get(wire)
    }

    pub fn insert_tool(&mut self, wire: String, server: &str, original: &str) {
        self.tools.insert(
            wire,
            ToolRoute {
                server: server.to_string(),
                original: original.to_string(),
            },
        );
    }
}
