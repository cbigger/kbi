//! The routing table and server listings (ADR-0013 d1 to d6, d10;
//! ADR-0018 d12).
//!
//! Each server's tool listing is mapped to wire names once, when it arrives.
//! The routing table maps every wire name back to its server and original
//! name, and is authoritative: splitting a wire name on the separator is only
//! a fallback for servers whose listing has not been fetched.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use kbi_names::wire::{WireFormat, COLLISION_HASH_LEN};
use serde_json::{json, Value};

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

    /// Remove every route to `server`.
    pub fn remove_server(&mut self, server: &str) {
        self.tools.retain(|_, r| r.server != server);
    }
}

/// One tool from a server's listing, with its wire name.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ToolEntry {
    pub wire: String,
    pub original: String,
    /// The name did not pass through unchanged (ADR-0013 d3).
    pub mapped: bool,
    /// The tool as the server listed it.
    pub def: Value,
}

impl ToolEntry {
    /// The tool as agents see it: the wire name, and for mapped names the
    /// original in `_meta` (ADR-0013 d6).
    pub fn for_agent(&self) -> Value {
        let mut def = self.def.clone();
        def["name"] = json!(self.wire);
        if self.mapped {
            if !def.get("_meta").is_some_and(Value::is_object) {
                def["_meta"] = json!({});
            }
            def["_meta"]["dev.kbi/originalName"] = json!(self.original);
        }
        def
    }
}

/// A server's complete tool listing.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct ServerListing {
    /// In the server's order.
    pub tools: Vec<ToolEntry>,
    /// A listing cap was reached (ADR-0018 d4).
    pub truncated: bool,
}

/// Something worth auditing found while mapping a listing.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum ListingIssue {
    /// An entry without a string `name`.
    InvalidEntry { index: usize },
    /// A second tool with the same original name; the first wins.
    Duplicate { original: String },
    /// A mapped name collided and was given the longer hash (ADR-0013 d5).
    Collision { original: String, wire: String },
    /// Even the longer hash collided, or the name could not be mapped.
    Unmappable { original: String, reason: String },
}

/// Map a server's raw tool listing to wire names.
///
/// Names that pass through claim their wire names first, then mapped names in
/// listing order, so a mapped name never displaces one that passes through.
/// Duplicates of an original name are dropped, first wins (ADR-0018 d12).
pub(super) fn map_tools(
    wire: &WireFormat,
    server: &str,
    items: Vec<Value>,
) -> (Vec<ToolEntry>, Vec<ListingIssue>) {
    let mut issues = Vec::new();
    let mut seen = BTreeSet::new();
    let mut named = Vec::new();
    for (index, def) in items.into_iter().enumerate() {
        let Some(original) = def.get("name").and_then(Value::as_str).map(str::to_string) else {
            issues.push(ListingIssue::InvalidEntry { index });
            continue;
        };
        if !seen.insert(original.clone()) {
            issues.push(ListingIssue::Duplicate { original });
            continue;
        }
        named.push((original, def));
    }

    let mut claimed: BTreeSet<String> = named
        .iter()
        .filter(|(o, _)| wire.passes_through(server, o))
        .map(|(o, _)| format!("{server}{}{o}", wire.separator()))
        .collect();
    let mut wires: BTreeMap<usize, (String, bool)> = BTreeMap::new();
    for (i, (original, _)) in named.iter().enumerate() {
        if wire.passes_through(server, original) {
            wires.insert(
                i,
                (format!("{server}{}{original}", wire.separator()), false),
            );
            continue;
        }
        let mapped = match wire.name(server, original) {
            Ok(w) if !claimed.contains(&w) => Ok(w),
            Ok(_) => match wire.mapped(server, original, COLLISION_HASH_LEN) {
                Ok(w) if !claimed.contains(&w) => {
                    issues.push(ListingIssue::Collision {
                        original: original.clone(),
                        wire: w.clone(),
                    });
                    Ok(w)
                }
                Ok(w) => Err(format!("{w} collides even with the long hash")),
                Err(e) => Err(e.to_string()),
            },
            Err(e) => Err(e.to_string()),
        };
        match mapped {
            Ok(w) => {
                claimed.insert(w.clone());
                wires.insert(i, (w, true));
            }
            Err(reason) => issues.push(ListingIssue::Unmappable {
                original: original.clone(),
                reason,
            }),
        }
    }

    let entries = named
        .into_iter()
        .enumerate()
        .filter_map(|(i, (original, def))| {
            let (wire, mapped) = wires.remove(&i)?;
            Some(ToolEntry {
                wire,
                original,
                mapped,
                def,
            })
        })
        .collect();
    (entries, issues)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools(names: &[&str]) -> Vec<Value> {
        names
            .iter()
            .map(|n| json!({"name": n, "inputSchema": {"type":"object"}}))
            .collect()
    }

    #[test]
    fn pass_through_and_mapped() {
        let w = WireFormat::default();
        let (e, issues) = map_tools(&w, "myserver", tools(&["query", "admin.tools.list"]));
        assert!(issues.is_empty());
        assert_eq!(e[0].wire, "myserver__query");
        assert!(!e[0].mapped);
        assert!(e[1].wire.starts_with("myserver__admin_tools_list_"));
        assert_eq!(e[1].wire.len(), "myserver__admin_tools_list_".len() + 6);
        assert!(e[1].mapped);
        let agent = e[1].for_agent();
        assert_eq!(agent["name"], json!(e[1].wire));
        assert_eq!(agent["_meta"]["dev.kbi/originalName"], "admin.tools.list");
        assert!(e[0].for_agent().get("_meta").is_none());
    }

    #[test]
    fn mapping_is_independent_of_other_tools() {
        let w = WireFormat::default();
        let (a, _) = map_tools(&w, "s", tools(&["a.b"]));
        let (b, _) = map_tools(&w, "s", tools(&["x", "a.b", "y.z"]));
        assert_eq!(a[0].wire, b[1].wire);
    }

    #[test]
    fn duplicates_first_wins_and_invalid_entries_are_skipped() {
        let w = WireFormat::default();
        let mut items = tools(&["q", "q"]);
        items[1]["description"] = json!("second");
        items.push(json!({"description": "no name"}));
        let (e, issues) = map_tools(&w, "s", items);
        assert_eq!(e.len(), 1);
        assert!(e[0].def.get("description").is_none());
        assert_eq!(
            issues,
            vec![
                ListingIssue::Duplicate {
                    original: "q".into()
                },
                ListingIssue::InvalidEntry { index: 2 },
            ]
        );
    }

    #[test]
    fn collision_with_a_passed_through_name_gets_the_long_hash() {
        let w = WireFormat::default();
        let short = w.name("s", "a.b").unwrap();
        let literal = short.strip_prefix("s__").unwrap().to_string();
        // The mapped tool comes first; the passed-through one still keeps its name.
        let (e, issues) = map_tools(&w, "s", tools(&["a.b", &literal]));
        assert_eq!(e[1].wire, short);
        assert!(!e[1].mapped);
        assert_eq!(e[0].wire.len(), short.len() + 6);
        assert!(
            matches!(&issues[..], [ListingIssue::Collision { original, .. }] if original == "a.b")
        );
    }

    #[test]
    fn meta_is_merged_not_replaced() {
        let w = WireFormat::default();
        let items = vec![json!({"name":"a.b","_meta":{"x":1}})];
        let (e, _) = map_tools(&w, "s", items);
        let agent = e[0].for_agent();
        assert_eq!(agent["_meta"]["x"], 1);
        assert_eq!(agent["_meta"]["dev.kbi/originalName"], "a.b");
    }
}
