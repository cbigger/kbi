//! The routing table and server listings (ADR-0013 d1 to d6, d10, d12;
//! ADR-0018 d12).
//!
//! Each listing is mapped once, when it arrives: tool and prompt names to wire
//! names, resource URIs and templates to `kbi://<server>/<original>`. The
//! routing table maps every tool and prompt wire name back to its server and
//! original name, and is authoritative: splitting a wire name on the
//! separator is only a fallback for servers whose listing has not been
//! fetched. Resource URIs need no table, because reversal is textual.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use kbi_names::wire::{WireFormat, COLLISION_HASH_LEN};
use serde_json::{json, Value};

use crate::mcp::protocol;

/// The four listings a server can offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum ListKind {
    Tools,
    Prompts,
    Resources,
    Templates,
}

impl ListKind {
    pub fn method(self) -> &'static str {
        match self {
            ListKind::Tools => protocol::METHOD_TOOLS_LIST,
            ListKind::Prompts => protocol::METHOD_PROMPTS_LIST,
            ListKind::Resources => protocol::METHOD_RESOURCES_LIST,
            ListKind::Templates => protocol::METHOD_RESOURCES_TEMPLATES_LIST,
        }
    }

    /// The array in the listing result.
    pub fn result_key(self) -> &'static str {
        match self {
            ListKind::Tools => "tools",
            ListKind::Prompts => "prompts",
            ListKind::Resources => "resources",
            ListKind::Templates => "resourceTemplates",
        }
    }

    /// The server capability that offers this listing.
    pub fn capability(self) -> &'static str {
        match self {
            ListKind::Tools => "tools",
            ListKind::Prompts => "prompts",
            ListKind::Resources | ListKind::Templates => "resources",
        }
    }

    /// The `list_changed` notification agents receive when it changes.
    pub fn agent_notification(self) -> &'static str {
        match self {
            ListKind::Tools => protocol::NOTIF_TOOLS_LIST_CHANGED,
            ListKind::Prompts => protocol::NOTIF_PROMPTS_LIST_CHANGED,
            ListKind::Resources | ListKind::Templates => protocol::NOTIF_RESOURCES_LIST_CHANGED,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ListKind::Tools => "tools",
            ListKind::Prompts => "prompts",
            ListKind::Resources => "resources",
            ListKind::Templates => "resource templates",
        }
    }

    /// The field that identifies an entry.
    fn key_field(self) -> &'static str {
        match self {
            ListKind::Tools | ListKind::Prompts => "name",
            ListKind::Resources => "uri",
            ListKind::Templates => "uriTemplate",
        }
    }

    /// Whether entries are identified by name (mapped to wire names) rather
    /// than by URI.
    pub fn is_named(self) -> bool {
        matches!(self, ListKind::Tools | ListKind::Prompts)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Route {
    pub server: String,
    /// The name as the server knows it.
    pub original: String,
}

#[derive(Debug, Default)]
pub(super) struct RoutingTable {
    tools: HashMap<String, Route>,
    prompts: HashMap<String, Route>,
}

impl RoutingTable {
    fn map(&self, kind: ListKind) -> Option<&HashMap<String, Route>> {
        match kind {
            ListKind::Tools => Some(&self.tools),
            ListKind::Prompts => Some(&self.prompts),
            _ => None,
        }
    }

    fn map_mut(&mut self, kind: ListKind) -> Option<&mut HashMap<String, Route>> {
        match kind {
            ListKind::Tools => Some(&mut self.tools),
            ListKind::Prompts => Some(&mut self.prompts),
            _ => None,
        }
    }

    pub fn route(&self, kind: ListKind, wire: &str) -> Option<&Route> {
        self.map(kind)?.get(wire)
    }

    #[cfg(test)]
    pub fn tool(&self, wire: &str) -> Option<&Route> {
        self.route(ListKind::Tools, wire)
    }

    pub fn insert(&mut self, kind: ListKind, wire: String, server: &str, original: &str) {
        if let Some(map) = self.map_mut(kind) {
            let route = Route {
                server: server.to_string(),
                original: original.to_string(),
            };
            map.insert(wire, route);
        }
    }

    #[cfg(test)]
    pub fn insert_tool(&mut self, wire: String, server: &str, original: &str) {
        self.insert(ListKind::Tools, wire, server, original);
    }

    /// Remove every route of `kind` to `server`.
    pub fn remove(&mut self, server: &str, kind: ListKind) {
        if let Some(map) = self.map_mut(kind) {
            map.retain(|_, r| r.server != server);
        }
    }
}

/// One entry of a server's listing: a tool, prompt, resource or template.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Entry {
    /// The wire name, or the `kbi://` URI.
    pub wire: String,
    /// The name or URI as the server knows it.
    pub original: String,
    /// A name that did not pass through unchanged (ADR-0013 d3).
    pub mapped: bool,
    /// The entry as the server listed it.
    pub def: Value,
}

impl Entry {
    /// The entry as agents see it. Mapped names carry the original in
    /// `_meta` (ADR-0013 d6).
    pub fn for_agent(&self, kind: ListKind) -> Value {
        let mut def = self.def.clone();
        def[kind.key_field()] = json!(self.wire);
        if self.mapped {
            if !def.get("_meta").is_some_and(Value::is_object) {
                def["_meta"] = json!({});
            }
            def["_meta"]["dev.kbi/originalName"] = json!(self.original);
        }
        def
    }
}

/// A server's complete listing of one kind.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Listing {
    /// In the server's order.
    pub entries: Vec<Entry>,
    /// A listing cap was reached (ADR-0018 d4).
    pub truncated: bool,
    /// Loaded from the cache, and not yet confirmed by a live listing.
    pub from_cache: bool,
}

impl Listing {
    /// The same content, wherever it came from.
    pub fn same_as(&self, other: &Listing) -> bool {
        self.entries == other.entries && self.truncated == other.truncated
    }
}

/// Something worth auditing found while mapping a listing.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum ListingIssue {
    /// An entry without its identifying string field.
    InvalidEntry { index: usize },
    /// A second entry with the same original name or URI; the first wins.
    Duplicate { original: String },
    /// A mapped name collided and was given the longer hash (ADR-0013 d5).
    Collision { original: String, wire: String },
    /// Even the longer hash collided, or the name could not be mapped.
    Unmappable { original: String, reason: String },
}

/// Entries with their identifying field, duplicates dropped (first wins,
/// ADR-0018 d12).
fn identify(
    kind: ListKind,
    items: Vec<Value>,
    issues: &mut Vec<ListingIssue>,
) -> Vec<(String, Value)> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (index, def) in items.into_iter().enumerate() {
        let original = def
            .get(kind.key_field())
            .and_then(Value::as_str)
            .map(str::to_string);
        let Some(original) = original else {
            issues.push(ListingIssue::InvalidEntry { index });
            continue;
        };
        if !seen.insert(original.clone()) {
            issues.push(ListingIssue::Duplicate { original });
            continue;
        }
        out.push((original, def));
    }
    out
}

/// Map a raw listing of `kind` from `server`.
pub(super) fn map_listing(
    wire: &WireFormat,
    scheme: &str,
    server: &str,
    kind: ListKind,
    items: Vec<Value>,
) -> (Vec<Entry>, Vec<ListingIssue>) {
    if kind.is_named() {
        return map_names(wire, server, kind, items);
    }
    let mut issues = Vec::new();
    let entries = identify(kind, items, &mut issues)
        .into_iter()
        .map(|(original, def)| Entry {
            wire: kbi_names::uri::to_wire(scheme, server, &original),
            original,
            mapped: false,
            def,
        })
        .collect();
    (entries, issues)
}

/// Map tool or prompt names to wire names.
///
/// Names that pass through claim their wire names first, then mapped names in
/// listing order, so a mapped name never displaces one that passes through.
pub(super) fn map_names(
    wire: &WireFormat,
    server: &str,
    kind: ListKind,
    items: Vec<Value>,
) -> (Vec<Entry>, Vec<ListingIssue>) {
    let mut issues = Vec::new();
    let named = identify(kind, items, &mut issues);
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
            Some(Entry {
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

    const T: ListKind = ListKind::Tools;

    fn tools(names: &[&str]) -> Vec<Value> {
        names
            .iter()
            .map(|n| json!({"name": n, "inputSchema": {"type":"object"}}))
            .collect()
    }

    #[test]
    fn pass_through_and_mapped() {
        let w = WireFormat::default();
        let (e, issues) = map_names(&w, "myserver", T, tools(&["query", "admin.tools.list"]));
        assert!(issues.is_empty());
        assert_eq!(e[0].wire, "myserver__query");
        assert!(!e[0].mapped);
        assert!(e[1].wire.starts_with("myserver__admin_tools_list_"));
        assert_eq!(e[1].wire.len(), "myserver__admin_tools_list_".len() + 6);
        assert!(e[1].mapped);
        let agent = e[1].for_agent(T);
        assert_eq!(agent["name"], json!(e[1].wire));
        assert_eq!(agent["_meta"]["dev.kbi/originalName"], "admin.tools.list");
        assert!(e[0].for_agent(T).get("_meta").is_none());
    }

    #[test]
    fn mapping_is_independent_of_other_tools() {
        let w = WireFormat::default();
        let (a, _) = map_names(&w, "s", T, tools(&["a.b"]));
        let (b, _) = map_names(&w, "s", T, tools(&["x", "a.b", "y.z"]));
        assert_eq!(a[0].wire, b[1].wire);
    }

    #[test]
    fn duplicates_first_wins_and_invalid_entries_are_skipped() {
        let w = WireFormat::default();
        let mut items = tools(&["q", "q"]);
        items[1]["description"] = json!("second");
        items.push(json!({"description": "no name"}));
        let (e, issues) = map_names(&w, "s", T, items);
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
        let (e, issues) = map_names(&w, "s", T, tools(&["a.b", &literal]));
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
        let (e, _) = map_names(&w, "s", T, items);
        let agent = e[0].for_agent(T);
        assert_eq!(agent["_meta"]["x"], 1);
        assert_eq!(agent["_meta"]["dev.kbi/originalName"], "a.b");
    }

    #[test]
    fn resources_and_templates_are_prefixed_verbatim() {
        let w = WireFormat::default();
        let items = vec![
            json!({"uri":"file:///home/u/notes.md","name":"notes"}),
            json!({"uri":"file:///home/u/notes.md","name":"again"}),
            json!({"name":"no uri"}),
        ];
        let (e, issues) = map_listing(&w, "kbi", "notes", ListKind::Resources, items);
        assert_eq!(e.len(), 1);
        assert_eq!(issues.len(), 2);
        let agent = e[0].for_agent(ListKind::Resources);
        assert_eq!(agent["uri"], "kbi://notes/file:///home/u/notes.md");
        assert_eq!(agent["name"], "notes");
        assert!(agent.get("_meta").is_none());

        let items = vec![json!({"uriTemplate":"file:///{path}","name":"file"})];
        let (e, _) = map_listing(&w, "kbi", "notes", ListKind::Templates, items);
        assert_eq!(
            e[0].for_agent(ListKind::Templates)["uriTemplate"],
            "kbi://notes/file:///{path}"
        );
    }

    #[test]
    fn prompts_and_tools_have_separate_routes() {
        let mut t = RoutingTable::default();
        t.insert(ListKind::Prompts, "s__a".into(), "s", "a");
        assert!(t.tool("s__a").is_none());
        assert_eq!(t.route(ListKind::Prompts, "s__a").unwrap().original, "a");
        t.remove("s", ListKind::Prompts);
        assert!(t.route(ListKind::Prompts, "s__a").is_none());
    }
}
