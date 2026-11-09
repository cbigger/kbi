//! What an agent sees: the aggregated `tools/list`, the meta-tools and KBI
//! instructions (architecture.md section 7; ADR-0019).
//!
//! - `tools/list` holds the agent's Tier 1 tools and the two meta-tools.
//! - Every other permitted server is a namespace, named in KBI instructions
//!   and opened on demand with `list_namespace_tools` and `read_skill`.
//! - Hide lists and the exec gate apply everywhere, and nothing reveals a
//!   server the agent may not use.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::errors::unavailable;
use super::instructions::{self, sanitize_summary};
use super::listings::PendingOp;
use super::requests::is_exec_gated;
use super::session::Origin;
use super::{ConnId, Dest, Router};
use crate::jsonrpc::types::{Request, RequestId, Response, RpcError};
use crate::mcp::protocol;

pub const LIST_NAMESPACE_TOOLS: &str = "list_namespace_tools";
pub const READ_SKILL: &str = "read_skill";

pub fn is_meta_tool(name: &str) -> bool {
    name == LIST_NAMESPACE_TOOLS || name == READ_SKILL
}

/// The meta-tools, as listed in `tools/list`.
fn meta_tools() -> Vec<Value> {
    vec![
        json!({
            "name": LIST_NAMESPACE_TOOLS,
            "description": "List a namespace's tools with their full schemas and original names, \
                            plus that server's own instructions. With no namespace, list the \
                            namespaces currently available to you.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "namespace": { "type": "string", "description": "The namespace (server name)." }
                },
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true }
        }),
        json!({
            "name": READ_SKILL,
            "description": "Read a namespace's usage guide (its SKILL.md), followed by that \
                            server's own instructions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "namespace": { "type": "string", "description": "The namespace (server name)." }
                },
                "required": ["namespace"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true }
        }),
    ]
}

/// A successful meta-tool result: structured, with the serialized JSON as
/// text for clients that do not read `structuredContent`.
fn tool_json(value: Value) -> Value {
    json!({
        "content": [{ "type": "text", "text": value.to_string() }],
        "structuredContent": value,
    })
}

fn tool_text(text: String) -> Value {
    json!({ "content": [{ "type": "text", "text": text }] })
}

/// A meta-tool error the model can act on (MCP: tool errors are results).
fn tool_error(text: String) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

impl Router {
    fn username(&self, conn: ConnId) -> Option<String> {
        self.agents[&conn].username().map(str::to_string)
    }

    /// Whether `tool` requires exec: the compiled-in gate, or an extra gate
    /// from tiers.yaml (ADR-0010 d18).
    pub(super) fn requires_exec(&self, server: &str, tool: &str) -> bool {
        is_exec_gated(server, tool) || self.tiers.is_extra_gated(server, tool)
    }

    /// Whether `conn` may see and call `tool` of a server it may use.
    fn tool_visible(&self, conn: ConnId, server: &str, tool: &str) -> bool {
        !self.tiers.is_hidden(server, tool)
            && (!self.requires_exec(server, tool) || self.agents[&conn].has_exec())
    }

    /// Installed servers `conn` may use.
    fn permitted(&self, conn: ConnId) -> impl Iterator<Item = &String> + '_ {
        let agent = &self.agents[&conn];
        self.catalog
            .servers
            .keys()
            .filter(move |s| agent.may_use(s))
    }

    /// Permitted servers with Tier 1 placement for `conn`.
    pub(super) fn tier1_servers(&self, conn: ConnId) -> BTreeSet<String> {
        let user = self.username(conn);
        self.permitted(conn)
            .filter(|s| self.tiers.has_tier1_placement(s, user.as_deref()))
            .cloned()
            .collect()
    }

    /// `conn`'s Tier 2 namespaces: permitted servers with no Tier 1
    /// placement, by name, with their summaries.
    fn namespaces(&self, conn: ConnId) -> Vec<(String, Option<String>)> {
        let user = self.username(conn);
        self.permitted(conn)
            .filter(|s| !self.tiers.has_tier1_placement(s, user.as_deref()))
            .map(|s| (s.clone(), self.catalog.servers[s].summary.clone()))
            .collect()
    }

    /// KBI instructions for `conn` (the fallback until agent-gateway's
    /// profiles arrive in Phase 6).
    pub(super) fn kbi_instructions(&self, conn: ConnId) -> String {
        instructions::fallback(&self.namespaces(conn))
    }

    /// Start fetching Tier 1 listings as soon as the agent is known
    /// (ADR-0015 d5), so its first `tools/list` is quick.
    pub(super) fn prefetch_tier1(&mut self, conn: ConnId) {
        let servers = self.tier1_servers(conn);
        self.ensure_listings(conn, &servers);
    }

    // ── tools/list ──────────────────────────────────────────────────────────

    pub(super) fn agent_tools_list(&mut self, conn: ConnId, req: Request) {
        if req.params.as_ref().and_then(|p| p.get("cursor")).is_some() {
            let error =
                RpcError::invalid_params("tools/list is a single page; no cursor was issued");
            return self.respond_error(Dest::Agent(conn), Some(req.id), error);
        }
        let servers = self.tier1_servers(conn);
        let (waiting, failed) = self.ensure_listings(conn, &servers);
        self.answer_when_listed(conn, req.id, PendingOp::ToolsList, waiting, failed);
    }

    /// The agent's Tier 1 tools, by server name then listing order, followed
    /// by the meta-tools. One page, no cursor (ADR-0018 d5).
    pub(super) fn answer_tools_list(&mut self, conn: ConnId, id: RequestId) {
        let user = self.username(conn);
        let mut tools = Vec::new();
        for server in self.tier1_servers(conn) {
            let Some(listing) = self.listings.get(&server) else {
                continue;
            };
            for t in &listing.tools {
                if self.tiers.is_tier1(&server, &t.original, user.as_deref())
                    && self.tool_visible(conn, &server, &t.original)
                {
                    tools.push(t.for_agent());
                }
            }
        }
        tools.extend(meta_tools());
        self.respond(Dest::Agent(conn), id, json!({ "tools": tools }));
    }

    // ── meta-tools ──────────────────────────────────────────────────────────

    pub(super) fn meta_tool_call(&mut self, conn: ConnId, id: RequestId, name: &str, args: Value) {
        let namespace = match args.get("namespace") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => {
                let result = tool_error("namespace must be a string".into());
                return self.respond(Dest::Agent(conn), id, result);
            }
        };
        match (name, namespace) {
            (LIST_NAMESPACE_TOOLS, None) => {
                let namespaces: Vec<Value> = self
                    .namespaces(conn)
                    .into_iter()
                    .map(|(name, summary)| {
                        let summary = summary.map(|s| sanitize_summary(&s));
                        json!({ "namespace": name, "summary": summary })
                    })
                    .collect();
                let result = tool_json(json!({ "namespaces": namespaces }));
                self.respond(Dest::Agent(conn), id, result);
            }
            (_, None) => {
                let result = tool_error("read_skill needs a namespace".into());
                self.respond(Dest::Agent(conn), id, result);
            }
            (_, Some(server)) if !self.namespace_permitted(conn, &server) => {
                // The same answer whether the server is missing or forbidden.
                let result = tool_error(format!("unknown namespace: {server}"));
                self.respond(Dest::Agent(conn), id, result);
            }
            (LIST_NAMESPACE_TOOLS, Some(server)) => {
                let wanted = BTreeSet::from([server.clone()]);
                let (waiting, failed) = self.ensure_listings(conn, &wanted);
                let op = PendingOp::NamespaceTools { server };
                self.answer_when_listed(conn, id, op, waiting, failed);
            }
            (_, Some(server)) => self.read_skill(conn, id, server),
        }
    }

    fn namespace_permitted(&self, conn: ConnId, server: &str) -> bool {
        self.catalog.contains(server) && self.agents[&conn].may_use(server)
    }

    /// `list_namespace_tools` for one namespace: every tool the agent may
    /// see, with its wire and original names, and the server's instructions.
    pub(super) fn answer_namespace_tools(&mut self, conn: ConnId, id: RequestId, server: &str) {
        let Some(listing) = self.listings.get(server) else {
            let error = unavailable(server, "no listing");
            return self.respond_error(Dest::Agent(conn), Some(id), error);
        };
        let tools: Vec<Value> = listing
            .tools
            .iter()
            .filter(|t| self.tool_visible(conn, server, &t.original))
            .map(|t| {
                let mut def = t.def.clone();
                def["name"] = json!(t.wire);
                def["originalName"] = json!(t.original);
                def
            })
            .collect();
        let mut out = json!({ "namespace": server, "tools": tools });
        if let Some(summary) = self
            .catalog
            .servers
            .get(server)
            .and_then(|e| e.summary.as_ref())
        {
            out["summary"] = json!(sanitize_summary(summary));
        }
        if listing.truncated {
            out["truncated"] = json!(true);
        }
        if let Some((text, cut)) = self.server_instructions.get(server) {
            out["instructions"] = json!(text);
            if *cut {
                out["instructionsTruncated"] = json!(true);
            }
        }
        self.respond(Dest::Agent(conn), id, tool_json(out));
    }

    /// `read_skill`: read the server's `skill://` resource over the agent's
    /// session (ADR-0015 d5: connected lazily).
    fn read_skill(&mut self, conn: ConnId, id: RequestId, server: String) {
        let uri = self.catalog.servers[&server]
            .skill_uri
            .clone()
            .unwrap_or_else(|| format!("skill://{server}/SKILL.md"));
        let session = match self.agent_session(conn, &server) {
            Ok(s) => s,
            Err(reason) => {
                return self.respond_error(
                    Dest::Agent(conn),
                    Some(id),
                    unavailable(&server, &reason),
                )
            }
        };
        let kernel_id = self.next_request_id();
        let request = Request::new(
            kernel_id,
            protocol::METHOD_RESOURCES_READ,
            Some(json!({ "uri": uri })),
        );
        let origin = Origin::Skill {
            conn,
            original_id: id,
            server,
        };
        self.submit(session, request, origin);
    }

    /// The server answered the `resources/read` behind `read_skill`.
    pub(super) fn skill_response(
        &mut self,
        conn: ConnId,
        id: RequestId,
        server: &str,
        resp: Response,
    ) {
        let result = match (resp.error, resp.result) {
            (Some(err), _) => tool_error(format!(
                "could not read the usage guide for {server}: {}",
                err.message
            )),
            (None, result) => {
                let texts: Vec<&str> = result
                    .as_ref()
                    .and_then(|r| r.get("contents"))
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|c| c.get("text").and_then(Value::as_str))
                            .collect()
                    })
                    .unwrap_or_default();
                if texts.is_empty() {
                    tool_error(format!("{server} returned no text for its usage guide"))
                } else {
                    let mut text = texts.join("\n\n");
                    if let Some((instructions, cut)) = self.server_instructions.get(server) {
                        text.push_str(&format!(
                            "\n\n---\nInstructions from the {server} server:\n\n{instructions}"
                        ));
                        if *cut {
                            text.push_str("\n[truncated]");
                        }
                    }
                    tool_text(text)
                }
            }
        };
        self.respond(Dest::Agent(conn), id, result);
    }
}
