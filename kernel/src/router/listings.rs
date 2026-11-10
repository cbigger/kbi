//! Fetching server listings (ADR-0015 d2, d5; ADR-0018 d4; ADR-0007 d9).
//!
//! A server's tools, prompts, resources and resource templates are fetched
//! page by page, following `nextCursor` within the caps, then mapped
//! ([`super::table`]) and kept per server, shared by every agent. Agent
//! requests that need a listing wait for it in [`Pending`].
//!
//! Listings are fetched over the session of the agent that needs them, so a
//! fetch has the same target, revision check and failure handling as the
//! agent's own requests. A `list_changed` from a server refreshes a listing
//! the kernel holds, over the session it arrived on, and agents are told when
//! what they can see has changed. The on-disk cache and control-session
//! refreshes arrive with the systemd lifecycle in Phase 2.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::agent::AgentState;
use super::errors::unavailable;
use super::session::{Origin, SessionState};
use super::table::{map_listing, ListKind, Listing, ListingIssue};
use super::{
    target_for, AuditEvent, Catalog, ConnId, Dest, Output, Router, SessionId, SessionOwner,
    SessionTarget,
};
use crate::jsonrpc::types::{Message, Request, RequestId, Response};

/// Pages fetched per listing before stopping (ADR-0018 d4).
pub const MAX_LISTING_PAGES: u32 = 100;
/// Entries kept per listing (ADR-0018 d4).
pub const MAX_LISTING_ENTRIES: usize = 10_000;

/// A listing: (server, kind).
pub(super) type ListKey = (String, ListKind);

/// A listing being fetched.
#[derive(Debug)]
pub(super) struct Fetch {
    pub session: SessionId,
    pub items: Vec<Value>,
    pub pages: u32,
    /// A `list_changed` arrived during the fetch: fetch again when done.
    pub stale: bool,
}

/// What an agent request waiting for listings will do once they arrive.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum PendingOp {
    /// `tools/list`, `prompts/list`, `resources/list` or
    /// `resources/templates/list`.
    List(ListKind),
    NamespaceTools {
        server: String,
    },
}

/// An agent request waiting for listings.
#[derive(Debug)]
pub(super) struct Pending {
    pub conn: ConnId,
    pub id: RequestId,
    pub op: PendingOp,
    /// Listings still being fetched.
    pub waiting: BTreeSet<ListKey>,
    /// Listings that could not be fetched, with the reason.
    pub failed: BTreeMap<ListKey, String>,
}

fn key(server: &str, kind: ListKind) -> ListKey {
    (server.to_string(), kind)
}

impl Router {
    /// The session `conn`'s account uses for `server`, opened if needed.
    pub(super) fn agent_session(
        &mut self,
        conn: ConnId,
        server: &str,
    ) -> Result<SessionId, String> {
        let target = self.agent_target(conn, server)?;
        let uid = self.agents[&conn].peer.uid;
        self.ensure_session(SessionOwner::Agent(uid), target)
    }

    /// The session `conn`'s account already has for `server`, if any.
    pub(super) fn existing_agent_session(&self, conn: ConnId, server: &str) -> Option<SessionId> {
        let target = self.agent_target(conn, server).ok()?;
        let uid = self.agents[&conn].peer.uid;
        self.session_index
            .get(&(SessionOwner::Agent(uid), target))
            .copied()
    }

    fn agent_target(&self, conn: ConnId, server: &str) -> Result<SessionTarget, String> {
        let user = self.agents[&conn].username();
        let target = target_for(server, user.unwrap_or_default());
        if matches!(target, SessionTarget::PerAgent { .. }) && user.is_none() {
            return Err("this account has no username for its per-agent instance".into());
        }
        Ok(target)
    }

    /// Whether a ready session's server offers `kind`. `None` until the
    /// session is ready and its capabilities are known.
    fn session_offers(&self, session: SessionId, kind: ListKind) -> Option<bool> {
        let s = self.sessions.get(&session)?;
        (s.state == SessionState::Ready).then(|| s.capabilities.get(kind.capability()).is_some())
    }

    /// Start fetching a listing over `session`, unless a fetch is already
    /// running. A server that does not offer the listing has an empty one.
    pub(super) fn start_fetch_on(&mut self, session: SessionId, server: &str, kind: ListKind) {
        let k = key(server, kind);
        if self.fetches.contains_key(&k) {
            return;
        }
        self.fetches.insert(
            k,
            Fetch {
                session,
                items: Vec::new(),
                pages: 0,
                stale: false,
            },
        );
        if self.session_offers(session, kind) == Some(false) {
            self.complete_unoffered(server, kind);
        } else {
            self.request_page(server, kind, session, None);
        }
    }

    fn request_page(
        &mut self,
        server: &str,
        kind: ListKind,
        session: SessionId,
        cursor: Option<String>,
    ) {
        let id = self.next_request_id();
        let params = cursor.map(|c| json!({ "cursor": c }));
        let origin = Origin::Listing {
            server: server.to_string(),
            kind,
        };
        self.submit(session, Request::new(id, kind.method(), params), origin);
    }

    /// Fetch every listing in `wanted` that is not loaded. Returns the
    /// listings being fetched and those that cannot be.
    pub(super) fn ensure_listings(
        &mut self,
        conn: ConnId,
        wanted: &BTreeSet<ListKey>,
    ) -> (BTreeSet<ListKey>, BTreeMap<ListKey, String>) {
        let mut waiting = BTreeSet::new();
        let mut failed = BTreeMap::new();
        for k in wanted {
            if self.listings.contains_key(k) {
                continue;
            }
            match self.agent_session(conn, &k.0) {
                Ok(session) => {
                    self.start_fetch_on(session, &k.0, k.1);
                    // An unoffered listing completes at once.
                    if !self.listings.contains_key(k) {
                        waiting.insert(k.clone());
                    }
                }
                Err(reason) => {
                    failed.insert(k.clone(), reason);
                }
            }
        }
        (waiting, failed)
    }

    /// A session became ready: send its queued requests, completing listing
    /// fetches its server does not offer instead of sending them.
    pub(super) fn flush_queue(&mut self, session: SessionId, queued: Vec<Request>) {
        for request in queued {
            let unoffered = match self.in_flight.get(&request.id).map(|e| &e.origin) {
                Some(Origin::Listing { server, kind })
                    if self.session_offers(session, *kind) == Some(false) =>
                {
                    Some((server.clone(), *kind))
                }
                _ => None,
            };
            match unoffered {
                Some((server, kind)) => {
                    self.forget(&request.id);
                    self.complete_unoffered(&server, kind);
                }
                None => self.send(Dest::Session(session), Message::Request(request)),
            }
        }
    }

    fn complete_unoffered(&mut self, server: &str, kind: ListKind) {
        if let Some(fetch) = self.fetches.remove(&key(server, kind)) {
            self.install_listing(server, kind, fetch, false);
        }
    }

    /// A page of a listing arrived.
    pub(super) fn listing_response(&mut self, server: String, kind: ListKind, resp: Response) {
        let k = key(&server, kind);
        if !self.fetches.contains_key(&k) {
            return;
        }
        if let Some(err) = resp.error {
            let reason = format!("{} failed: {} ({})", kind.method(), err.message, err.code);
            return self.fetch_failed(&server, kind, &reason);
        }
        let result = resp.result.unwrap_or(Value::Null);
        let Some(items) = result.get(kind.result_key()).and_then(Value::as_array) else {
            let reason = format!(
                "{} result has no {} array",
                kind.method(),
                kind.result_key()
            );
            return self.fetch_failed(&server, kind, &reason);
        };
        let cursor = result
            .get("nextCursor")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
            .map(str::to_string);
        let fetch = self.fetches.get_mut(&k).expect("checked above");
        fetch.pages += 1;
        let room = MAX_LISTING_ENTRIES - fetch.items.len();
        let overflow = items.len() > room;
        fetch.items.extend(items.iter().take(room).cloned());
        let full = fetch.pages >= MAX_LISTING_PAGES || fetch.items.len() >= MAX_LISTING_ENTRIES;
        match cursor {
            Some(cursor) if !full => {
                let session = fetch.session;
                self.request_page(&server, kind, session, Some(cursor));
            }
            more => {
                let truncated = overflow || more.is_some();
                let fetch = self.fetches.remove(&k).expect("checked above");
                self.install_listing(&server, kind, fetch, truncated);
            }
        }
    }

    /// A complete live listing: store it, answer whoever was waiting, update
    /// the cache, and tell agents if what they can see changed.
    fn install_listing(&mut self, server: &str, kind: ListKind, fetch: Fetch, truncated: bool) {
        let k = key(server, kind);
        if !self.catalog.contains(server) {
            self.resolve_waiters(&k, Some("server is not installed"));
            return;
        }
        if truncated {
            self.audit(
                AuditEvent::ListingTruncated,
                json!({ "server": server, "listing": kind.label(), "pages": fetch.pages, "entries": fetch.items.len() }),
            );
        }
        let changed = self.store_listing(server, kind, fetch.items, truncated, false);
        self.resolve_waiters(&k, None);
        self.write_cache(server);
        if changed {
            self.fan_out_change(server, kind);
        }
        if fetch.stale && self.sessions.contains_key(&fetch.session) {
            self.start_fetch_on(fetch.session, server, kind);
        }
    }

    /// Map a listing and hold it, updating the routing table. Returns whether
    /// it differs from the listing held before. Mapping issues are audited
    /// for live listings; a cached listing was audited when it was fetched.
    pub(super) fn store_listing(
        &mut self,
        server: &str,
        kind: ListKind,
        items: Vec<Value>,
        truncated: bool,
        from_cache: bool,
    ) -> bool {
        let scheme = self.settings.resource_scheme.clone();
        let (entries, issues) = map_listing(&self.settings.wire, &scheme, server, kind, items);
        for issue in issues.into_iter().filter(|_| !from_cache) {
            let listing = kind.label();
            let (event, detail) = match issue {
                ListingIssue::InvalidEntry { index } => (
                    AuditEvent::InvalidListingEntry,
                    json!({ "server": server, "listing": listing, "index": index, "reason": "no identifying field" }),
                ),
                ListingIssue::Duplicate { original } => (
                    AuditEvent::DuplicateName,
                    json!({ "server": server, "listing": listing, "name": original, "kept": "first" }),
                ),
                ListingIssue::Collision { original, wire } => (
                    AuditEvent::NameCollision,
                    json!({ "server": server, "listing": listing, "name": original, "wire": wire }),
                ),
                ListingIssue::Unmappable { original, reason } => (
                    AuditEvent::InvalidListingEntry,
                    json!({ "server": server, "listing": listing, "name": original, "reason": reason }),
                ),
            };
            self.audit(event, detail);
        }
        if kind.is_named() {
            self.table.remove(server, kind);
            for e in &entries {
                self.table.insert(kind, e.wire.clone(), server, &e.original);
            }
        }
        let listing = Listing {
            entries,
            truncated,
            from_cache,
        };
        self.listings
            .insert(key(server, kind), listing.clone())
            .is_some_and(|previous| !previous.same_as(&listing))
    }

    /// A fetch failed, or its session was lost. A listing already held is
    /// kept.
    pub(super) fn fetch_failed(&mut self, server: &str, kind: ListKind, reason: &str) {
        let k = key(server, kind);
        if self.fetches.remove(&k).is_none() {
            return;
        }
        self.audit(
            AuditEvent::ListingFailed,
            json!({ "server": server, "listing": kind.label(), "reason": reason }),
        );
        self.resolve_waiters(&k, Some(reason));
    }

    /// A fetch finished: answer every request that was waiting only for it,
    /// in the order they arrived.
    fn resolve_waiters(&mut self, k: &ListKey, failure: Option<&str>) {
        let mut done = Vec::new();
        let mut i = 0;
        while i < self.pending.len() {
            let p = &mut self.pending[i];
            if p.waiting.remove(k) {
                if let Some(reason) = failure {
                    p.failed.insert(k.clone(), reason.to_string());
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
        waiting: BTreeSet<ListKey>,
        failed: BTreeMap<ListKey, String>,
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
            // Listings that could not be fetched are left out; the reason is
            // in the audit log (ADR-0007 d7: one server's failure is not the
            // agent's failure).
            PendingOp::List(kind) => self.answer_list(p.conn, p.id, kind),
            PendingOp::NamespaceTools { server } => {
                match p.failed.get(&key(&server, ListKind::Tools)) {
                    Some(reason) => self.respond_error(
                        Dest::Agent(p.conn),
                        Some(p.id),
                        unavailable(&server, reason),
                    ),
                    None => self.answer_namespace_tools(p.conn, p.id, &server),
                }
            }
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

    // ── changes ─────────────────────────────────────────────────────────────

    /// `notifications/*/list_changed` from a server: refresh the listing the
    /// kernel holds, over the session it arrived on (ADR-0007 d9). Listings
    /// nobody has asked for yet are fetched when first needed.
    pub(super) fn refresh(&mut self, session: SessionId, kind: ListKind) {
        let Some(server) = self
            .sessions
            .get(&session)
            .map(|s| s.target.server().to_string())
        else {
            return;
        };
        let k = key(&server, kind);
        if let Some(fetch) = self.fetches.get_mut(&k) {
            fetch.stale = true;
        } else if self.listings.contains_key(&k) && self.catalog.contains(&server) {
            self.start_fetch_on(session, &server, kind);
        }
    }

    /// Initialized agents.
    fn ready_agents(&self) -> Vec<ConnId> {
        self.agents
            .iter()
            .filter(|(_, a)| a.state == AgentState::Ready)
            .map(|(c, _)| *c)
            .collect()
    }

    /// A refreshed listing changed: tell the agents that can see it. Tool
    /// changes matter only where the server is Tier 1; Tier 2 tools are
    /// fetched on demand through `list_namespace_tools`.
    fn fan_out_change(&mut self, server: &str, kind: ListKind) {
        for conn in self.ready_agents() {
            let sees = match kind {
                ListKind::Tools => self.tier1_servers(conn).contains(server),
                _ => self.agents[&conn].may_use(server),
            };
            if sees {
                self.notify(Dest::Agent(conn), kind.agent_notification(), None);
            }
        }
    }

    /// Tell every initialized agent that these listings may have changed.
    fn notify_all(&mut self, kinds: &[ListKind]) {
        let methods: BTreeSet<&'static str> =
            kinds.iter().map(|k| k.agent_notification()).collect();
        for conn in self.ready_agents() {
            for method in &methods {
                self.notify(Dest::Agent(conn), method, None);
            }
        }
    }

    /// The installed servers changed: forget listings of servers that are no
    /// longer installed and tell agents.
    pub(super) fn catalog_updated(&mut self, catalog: Catalog) {
        if catalog == self.catalog {
            return;
        }
        self.catalog = catalog;
        let gone: Vec<ListKey> = self
            .listings
            .keys()
            .filter(|(s, _)| !self.catalog.contains(s))
            .cloned()
            .collect();
        let mut removed = BTreeSet::new();
        for (server, kind) in gone {
            self.listings.remove(&(server.clone(), kind));
            self.table.remove(&server, kind);
            self.server_instructions.remove(&server);
            removed.insert(server);
        }
        for server in removed {
            self.out.push(Output::DeleteListingCache { server });
        }
        self.notify_all(&[ListKind::Tools, ListKind::Prompts, ListKind::Resources]);
    }

    /// tiers.yaml changed: placement and hide lists affect tools and prompts
    /// (ADR-0019 d5).
    pub(super) fn tiers_updated(&mut self, tiers: kbi_tiers::TierConfig) {
        if tiers == self.tiers {
            return;
        }
        self.tiers = tiers;
        self.notify_all(&[ListKind::Tools, ListKind::Prompts]);
    }
}
