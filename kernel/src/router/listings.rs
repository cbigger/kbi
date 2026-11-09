//! Fetching server listings (ADR-0015 d2, d5; ADR-0018 d4).
//!
//! A server's tool listing is fetched page by page, following `nextCursor`
//! within the caps, then mapped to wire names and entered in the routing
//! table. Listings are per server and shared by every agent. Agent requests
//! that need a listing wait for it in [`Pending`].
//!
//! Listings are fetched over the session of the agent that needs them, so the
//! fetch has the same target, revision check and failure handling as the
//! agent's own requests. The on-disk cache and control-session refreshes
//! arrive with the systemd lifecycle in Phase 2.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::errors::unavailable;
use super::session::Origin;
use super::table::{map_tools, ListingIssue, ServerListing};
use super::{target_for, AuditEvent, ConnId, Dest, Router, SessionId, SessionOwner, SessionTarget};
use crate::jsonrpc::types::{Request, RequestId, Response};
use crate::mcp::protocol;

/// Pages fetched per listing before stopping (ADR-0018 d4).
pub const MAX_LISTING_PAGES: u32 = 100;
/// Entries kept per listing (ADR-0018 d4).
pub const MAX_LISTING_ENTRIES: usize = 10_000;

/// A listing being fetched.
#[derive(Debug)]
pub(super) struct Fetch {
    pub session: SessionId,
    pub items: Vec<Value>,
    pub pages: u32,
}

/// What an agent request waiting for listings will do once they arrive.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum PendingOp {
    ToolsList,
    NamespaceTools { server: String },
}

/// An agent request waiting for listings.
#[derive(Debug)]
pub(super) struct Pending {
    pub conn: ConnId,
    pub id: RequestId,
    pub op: PendingOp,
    /// Servers whose listings are still being fetched.
    pub waiting: BTreeSet<String>,
    /// Servers whose listings could not be fetched, with the reason.
    pub failed: BTreeMap<String, String>,
}

impl Router {
    /// The session `conn`'s account uses for `server`, opened if needed.
    pub(super) fn agent_session(
        &mut self,
        conn: ConnId,
        server: &str,
    ) -> Result<SessionId, String> {
        let agent = &self.agents[&conn];
        let uid = agent.peer.uid;
        let user = agent.username().map(str::to_string);
        let target = target_for(server, user.as_deref().unwrap_or_default());
        if matches!(target, SessionTarget::PerAgent { .. }) && user.is_none() {
            return Err("this account has no username for its per-agent instance".into());
        }
        Ok(self.ensure_session(SessionOwner::Agent(uid), target))
    }

    /// Start fetching `server`'s tools over `conn`'s session, unless a fetch
    /// is already running.
    fn start_fetch(&mut self, conn: ConnId, server: &str) -> Result<(), String> {
        if self.fetches.contains_key(server) {
            return Ok(());
        }
        let session = self.agent_session(conn, server)?;
        self.fetches.insert(
            server.to_string(),
            Fetch {
                session,
                items: Vec::new(),
                pages: 0,
            },
        );
        self.request_page(server, session, None);
        Ok(())
    }

    fn request_page(&mut self, server: &str, session: SessionId, cursor: Option<String>) {
        let id = self.next_request_id();
        let params = cursor.map(|c| json!({ "cursor": c }));
        self.submit(
            session,
            Request::new(id, protocol::METHOD_TOOLS_LIST, params),
            Origin::Listing {
                server: server.to_string(),
            },
        );
    }

    /// Fetch every listing in `servers` that is not loaded. Returns the
    /// servers being fetched and those that cannot be.
    pub(super) fn ensure_listings(
        &mut self,
        conn: ConnId,
        servers: &BTreeSet<String>,
    ) -> (BTreeSet<String>, BTreeMap<String, String>) {
        let mut waiting = BTreeSet::new();
        let mut failed = BTreeMap::new();
        for server in servers {
            if self.listings.contains_key(server) {
                continue;
            }
            match self.start_fetch(conn, server) {
                Ok(()) => {
                    waiting.insert(server.clone());
                }
                Err(reason) => {
                    failed.insert(server.clone(), reason);
                }
            }
        }
        (waiting, failed)
    }

    /// A page of a listing arrived.
    pub(super) fn listing_response(&mut self, server: String, resp: Response) {
        if !self.fetches.contains_key(&server) {
            return;
        }
        if let Some(err) = resp.error {
            let reason = format!("tools/list failed: {} ({})", err.message, err.code);
            return self.fetch_failed(&server, &reason);
        }
        let result = resp.result.unwrap_or(Value::Null);
        let Some(items) = result.get("tools").and_then(Value::as_array) else {
            return self.fetch_failed(&server, "tools/list result has no tools array");
        };
        let cursor = result
            .get("nextCursor")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
            .map(str::to_string);
        let fetch = self.fetches.get_mut(&server).expect("checked above");
        fetch.pages += 1;
        let room = MAX_LISTING_ENTRIES - fetch.items.len();
        let overflow = items.len() > room;
        fetch.items.extend(items.iter().take(room).cloned());
        let full = fetch.pages >= MAX_LISTING_PAGES || fetch.items.len() >= MAX_LISTING_ENTRIES;
        match cursor {
            Some(cursor) if !full => {
                let session = fetch.session;
                self.request_page(&server, session, Some(cursor));
            }
            more => {
                let truncated = overflow || more.is_some();
                let fetch = self.fetches.remove(&server).expect("checked above");
                self.install_listing(&server, fetch, truncated);
            }
        }
    }

    /// A complete listing: map names, update the routing table, and answer
    /// whoever was waiting.
    fn install_listing(&mut self, server: &str, fetch: Fetch, truncated: bool) {
        if !self.catalog.contains(server) {
            self.resolve_waiters(server, Some("server is not installed"));
            return;
        }
        if truncated {
            self.audit(
                AuditEvent::ListingTruncated,
                json!({ "server": server, "pages": fetch.pages, "entries": fetch.items.len() }),
            );
        }
        let (tools, issues) = map_tools(&self.settings.wire, server, fetch.items);
        for issue in issues {
            let (event, detail) = match issue {
                ListingIssue::InvalidEntry { index } => (
                    AuditEvent::InvalidListingEntry,
                    json!({ "server": server, "index": index, "reason": "no name" }),
                ),
                ListingIssue::Duplicate { original } => (
                    AuditEvent::DuplicateName,
                    json!({ "server": server, "name": original, "kept": "first" }),
                ),
                ListingIssue::Collision { original, wire } => (
                    AuditEvent::NameCollision,
                    json!({ "server": server, "name": original, "wire": wire }),
                ),
                ListingIssue::Unmappable { original, reason } => (
                    AuditEvent::InvalidListingEntry,
                    json!({ "server": server, "name": original, "reason": reason }),
                ),
            };
            self.audit(event, detail);
        }
        self.table.remove_server(server);
        for t in &tools {
            self.table.insert_tool(t.wire.clone(), server, &t.original);
        }
        self.listings
            .insert(server.to_string(), ServerListing { tools, truncated });
        self.resolve_waiters(server, None);
    }

    /// A fetch failed, or its session was lost.
    pub(super) fn fetch_failed(&mut self, server: &str, reason: &str) {
        if self.fetches.remove(server).is_none() {
            return;
        }
        self.audit(
            AuditEvent::ListingFailed,
            json!({ "server": server, "reason": reason }),
        );
        self.resolve_waiters(server, Some(reason));
    }

    /// `server`'s fetch finished: answer every request that was waiting only
    /// for it, in the order they arrived.
    fn resolve_waiters(&mut self, server: &str, failure: Option<&str>) {
        let mut done = Vec::new();
        let mut i = 0;
        while i < self.pending.len() {
            let p = &mut self.pending[i];
            if p.waiting.remove(server) {
                if let Some(reason) = failure {
                    p.failed.insert(server.to_string(), reason.to_string());
                }
                if p.waiting.is_empty() {
                    done.push(self.pending.remove(i));
                    continue;
                }
            }
            i += 1;
        }
        for p in done {
            self.answer_pending(p);
        }
    }

    /// Answer now if nothing is missing; otherwise hold the request.
    pub(super) fn answer_when_listed(
        &mut self,
        conn: ConnId,
        id: RequestId,
        op: PendingOp,
        waiting: BTreeSet<String>,
        failed: BTreeMap<String, String>,
    ) {
        let p = Pending {
            conn,
            id,
            op,
            waiting,
            failed,
        };
        if p.waiting.is_empty() {
            self.answer_pending(p);
        } else {
            self.pending.push(p);
        }
    }

    fn answer_pending(&mut self, p: Pending) {
        if !self.agents.contains_key(&p.conn) {
            return;
        }
        match p.op {
            // Servers that could not be listed are left out; the reason is
            // in the audit log (ADR-0007 d7: one server's failure is not the
            // agent's failure).
            PendingOp::ToolsList => self.answer_tools_list(p.conn, p.id),
            PendingOp::NamespaceTools { server } => match p.failed.get(&server) {
                Some(reason) => self.respond_error(
                    Dest::Agent(p.conn),
                    Some(p.id),
                    unavailable(&server, reason),
                ),
                None => self.answer_namespace_tools(p.conn, p.id, &server),
            },
        }
    }

    /// Whether `conn` has a request with this ID waiting for listings.
    pub(super) fn is_pending(&self, conn: ConnId, id: &RequestId) -> bool {
        self.pending.iter().any(|p| p.conn == conn && &p.id == id)
    }

    /// Drop waiting requests from `conn`: one ID, or all of them. Returns
    /// whether any were dropped.
    pub(super) fn drop_pending(&mut self, conn: ConnId, id: Option<&RequestId>) -> bool {
        let before = self.pending.len();
        self.pending
            .retain(|p| !(p.conn == conn && id.map_or(true, |id| &p.id == id)));
        self.pending.len() != before
    }

    /// Server and catalog changes: forget listings of servers that are no
    /// longer installed.
    pub(super) fn catalog_updated(&mut self, catalog: super::Catalog) {
        self.catalog = catalog;
        let gone: Vec<String> = self
            .listings
            .keys()
            .filter(|s| !self.catalog.contains(s))
            .cloned()
            .collect();
        for server in gone {
            self.listings.remove(&server);
            self.table.remove_server(&server);
            self.server_instructions.remove(&server);
        }
    }
}
