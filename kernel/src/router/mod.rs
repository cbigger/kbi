//! The router: the single owner of kernel state (ADR-0017 d1).
//!
//! [`Router::handle`] takes one [`Input`] and returns the [`Output`]s it
//! decided on. It never performs I/O, never waits, and never reads the clock;
//! the driver carries out the outputs and feeds results back as inputs. All
//! security logic is therefore testable by feeding inputs and checking
//! outputs (ADR-0017 d6).

mod agent;
mod cache;
mod discovery;
mod errors;
mod instructions;
mod lifecycle;
mod listings;
mod logging;
mod refresh;
mod requests;
mod resources;
mod rewrite;
mod session;
mod table;
pub mod types;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

use serde_json::Value;

use kbi_names::wire::WireFormat;
use kbi_tiers::TierConfig;

use crate::config::KernelConfig;
use crate::jsonrpc::types::{Message, Notification, Request, RequestId, Response, RpcError};

use agent::AgentConn;
use listings::{Fetch, ListKey, Pending};
use requests::InFlight;
use session::Session;
use table::{Listing, RoutingTable};
pub use types::*;

/// The MCP revision the kernel supports, on both sides (ADR-0018 d14, d15).
pub const PROTOCOL_VERSION: &str = crate::mcp::protocol::MCP_PROTOCOL_VERSION;

/// Router settings taken from kernel.toml.
#[derive(Debug, Clone)]
pub struct RouterSettings {
    pub connect_timeout: Duration,
    /// Idle sessions are released after this (ADR-0007 d6).
    pub idle_timeout: Duration,
    /// Reconnect cool-down after a failure, doubling to the maximum
    /// (ADR-0007 d7).
    pub backoff_initial: Duration,
    pub backoff_max: Duration,
    /// Session caps per shared server: Rings 0 and 1, and Ring 2
    /// (ADR-0007 d5).
    pub max_sessions: u32,
    pub max_sessions_ring2: u32,
    /// Connected accounts are looked up again this often (ADR-0009 d12).
    pub permission_refresh: Duration,
    /// Separator and wire-name budget (ADR-0013 d8).
    pub wire: WireFormat,
    /// Scheme of the kernel's resource URIs (ADR-0013 d14).
    pub resource_scheme: String,
}

impl From<&KernelConfig> for RouterSettings {
    fn from(c: &KernelConfig) -> Self {
        RouterSettings {
            connect_timeout: Duration::from_secs(c.connection.connect_timeout_secs),
            idle_timeout: Duration::from_secs(c.connection.idle_timeout_secs),
            backoff_initial: Duration::from_millis(c.connection.reconnect_backoff_initial_ms),
            backoff_max: Duration::from_millis(c.connection.reconnect_backoff_max_ms),
            max_sessions: c.connection.max_sessions_per_server,
            max_sessions_ring2: c.connection.max_sessions_per_server_ring2,
            permission_refresh: Duration::from_secs(c.permissions.policy_cache_ttl_secs),
            wire: c.routing.wire.clone(),
            resource_scheme: c.routing.resource_scheme.clone(),
        }
    }
}

impl Default for RouterSettings {
    fn default() -> Self {
        RouterSettings::from(&KernelConfig::default())
    }
}

pub struct Router {
    settings: RouterSettings,
    out: Vec<Output>,
    agents: BTreeMap<ConnId, AgentConn>,
    sessions: BTreeMap<SessionId, Session>,
    session_index: HashMap<(SessionOwner, SessionTarget), SessionId>,
    /// Installed servers (driver-supplied).
    catalog: Catalog,
    /// Placement and hide lists (tiers.yaml).
    tiers: TierConfig,
    table: RoutingTable,
    /// Complete listings, by (server, kind).
    listings: BTreeMap<ListKey, Listing>,
    /// Listings being fetched, by (server, kind).
    fetches: BTreeMap<ListKey, Fetch>,
    /// Agent requests waiting for listings, in arrival order.
    pending: Vec<Pending>,
    /// Each server's own `instructions`, capped, with whether they were cut
    /// (ADR-0019 d8, d9).
    server_instructions: BTreeMap<String, (String, bool)>,
    /// Resource subscriptions: (session, original URI) → the connections
    /// that subscribed. The server sees one subscription per session
    /// (ADR-0007 d19).
    subscriptions: BTreeMap<(SessionId, String), BTreeSet<ConnId>>,
    /// Every forwarded request, by kernel ID.
    in_flight: HashMap<RequestId, InFlight>,
    /// (agent connection, the agent's request ID) → kernel ID.
    agent_requests: HashMap<(ConnId, RequestId), RequestId>,
    /// (session, kernel progress token) → kernel ID (ADR-0007 d17).
    progress: HashMap<(SessionId, String), RequestId>,
    /// Reconnect cool-downs, by session key (ADR-0007 d7).
    backoff: HashMap<(SessionOwner, SessionTarget), lifecycle::Backoff>,
    /// A logical clock for least-recently-used order; the router reads no
    /// real clock.
    use_clock: u64,
    /// The permission refresh timer is running.
    refresh_armed: bool,
    /// Accounts with a refresh lookup in progress.
    refreshing: BTreeSet<u32>,
    next_session: u64,
    next_request: i64,
}

impl Router {
    pub fn new(settings: RouterSettings) -> Self {
        Router {
            settings,
            out: Vec::new(),
            agents: BTreeMap::new(),
            sessions: BTreeMap::new(),
            session_index: HashMap::new(),
            catalog: Catalog::default(),
            tiers: TierConfig::default(),
            table: RoutingTable::default(),
            listings: BTreeMap::new(),
            fetches: BTreeMap::new(),
            pending: Vec::new(),
            server_instructions: BTreeMap::new(),
            subscriptions: BTreeMap::new(),
            backoff: HashMap::new(),
            use_clock: 0,
            refresh_armed: false,
            refreshing: BTreeSet::new(),
            in_flight: HashMap::new(),
            agent_requests: HashMap::new(),
            progress: HashMap::new(),
            next_session: 1,
            next_request: 1,
        }
    }

    /// Process one input and return the outputs it produced, in order.
    pub fn handle(&mut self, input: Input) -> Vec<Output> {
        match input {
            Input::AgentConnected { conn, peer } => self.agent_connected(conn, peer),
            Input::PermissionsResolved { conn, permissions } => {
                self.permissions_resolved(conn, permissions)
            }
            Input::PermissionsFailed { conn, reason } => self.permissions_failed(conn, reason),
            Input::PermissionsRefreshed { uid, result } => self.permissions_refreshed(uid, result),
            Input::AgentMessage { conn, message } => self.agent_message(conn, message),
            Input::AgentMalformed { conn, error } => self.agent_malformed(conn, error),
            Input::AgentClosed { conn, reason } => self.agent_closed(conn, reason),
            Input::SessionConnected { session } => self.session_connected(session),
            Input::SessionConnectFailed { session, reason } => {
                self.session_failed(session, &format!("connect failed: {reason}"), false)
            }
            Input::SessionMessage { session, message } => self.session_message(session, message),
            Input::SessionMalformed { session, error } => self.session_malformed(session, error),
            Input::SessionClosed { session, reason } => self.session_closed(session, reason),
            Input::TimerFired { timer } => self.timer_fired(timer),
            Input::CatalogUpdated { catalog } => self.catalog_updated(catalog),
            Input::TiersUpdated { tiers } => self.tiers_updated(tiers),
            Input::ListingCacheLoaded { server, document } => self.cache_loaded(server, document),
        }
        std::mem::take(&mut self.out)
    }

    // ── output helpers ──────────────────────────────────────────────────────

    fn send(&mut self, dest: Dest, message: Message) {
        self.out.push(Output::Send { dest, message });
    }

    fn respond(&mut self, dest: Dest, id: RequestId, result: Value) {
        self.send(dest, Message::Response(Response::success(id, result)));
    }

    fn respond_error(&mut self, dest: Dest, id: Option<RequestId>, error: RpcError) {
        self.send(dest, Message::Response(Response::error_for(id, error)));
    }

    fn notify(&mut self, dest: Dest, method: &str, params: Option<Value>) {
        self.send(
            dest,
            Message::Notification(Notification::new(method, params)),
        );
    }

    fn request(&mut self, dest: Dest, id: RequestId, method: &str, params: Option<Value>) {
        self.send(dest, Message::Request(Request::new(id, method, params)));
    }

    fn audit(&mut self, event: AuditEvent, detail: Value) {
        self.out.push(Output::Audit(AuditRecord { event, detail }));
    }

    /// A fresh ID for a request the kernel sends to a server.
    fn next_request_id(&mut self) -> RequestId {
        let id = self.next_request;
        self.next_request += 1;
        RequestId::Number(id)
    }

    fn timer_fired(&mut self, timer: TimerId) {
        match timer {
            TimerId::Connect(session) => self.connect_timeout(session),
            TimerId::Idle {
                session,
                generation,
            } => self.idle_timer(session, generation),
            TimerId::Backoff { owner, target } => self.backoff_over(owner, target),
            TimerId::PermissionRefresh => self.refresh_due(),
        }
    }
}

/// Where a server lives (ADR-0011 d1). Core-fs is per agent; other shipped
/// names are system servers; everything else is an installed shared server.
/// Per-agent packages (ADR-0020) are added in Phase 9.
pub fn target_for(server: &str, user: &str) -> SessionTarget {
    if server == "core-fs" {
        SessionTarget::PerAgent {
            server: server.to_string(),
            user: user.to_string(),
        }
    } else if kbi_names::is_shipped_server_name(server) {
        SessionTarget::System {
            server: server.to_string(),
        }
    } else {
        SessionTarget::Installed {
            server: server.to_string(),
        }
    }
}
