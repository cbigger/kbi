//! The router's vocabulary: identifiers, inputs and outputs.
//!
//! The router does no I/O (ADR-0017 d1, d3). Everything that happens reaches
//! it as an [`Input`], and everything it decides leaves as an [`Output`] for
//! the driver to carry out.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde_json::Value;

use crate::jsonrpc::parser::ParseError;
use crate::jsonrpc::types::Message;

/// An agent's connection to `kernel.sock`. Several connections may belong to
/// the same agent (ADR-0014 d6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ConnId(pub u64);

/// A kernel connection to a server: one MCP session (ADR-0007 d1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(pub u64);

impl std::fmt::Display for ConnId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "c{}", self.0)
    }
}

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "s{}", self.0)
    }
}

/// Credentials of an agent connection's peer (SO_PEERCRED).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
    pub uid: u32,
    pub gid: u32,
    pub pid: i32,
}

/// What an agent may use, as resolved by the driver from the account's groups
/// (ADR-0009 d9, d10; ADR-0018 d16).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Permissions {
    /// The account's username, if it has one.
    pub username: Option<String>,
    /// Servers granted through `kbi-server-<name>` memberships.
    pub servers: BTreeSet<String>,
    /// Member of `kbi-exec`.
    pub exec: bool,
    /// Root, or the kernel's own UID: every server and every gated tool.
    pub full_access: bool,
}

impl Permissions {
    /// Whether these permissions allow `server`. Every agent has its own
    /// core-fs (ADR-0003 d1); other servers need `kbi-server-<name>` or full
    /// access.
    pub fn permits(&self, server: &str) -> bool {
        self.full_access || server == "core-fs" || self.servers.contains(server)
    }

    /// Whether these permissions allow exec-gated tools (ADR-0003 d5,
    /// ADR-0010 d18).
    pub fn has_exec(&self) -> bool {
        self.full_access || self.exec
    }
}

/// Who a session works for. Sessions are keyed by (owner, target), so all
/// connections from one account share its sessions (ADR-0014 d6).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SessionOwner {
    /// An agent account, by UID.
    Agent(u32),
    /// The kernel itself: listings and health only, no client capabilities
    /// (ADR-0007 d8, ADR-0015 d9).
    Control,
}

/// Where a session connects. The driver maps this to a socket path
/// (ADR-0011 d1).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SessionTarget {
    /// A shipped system server: `/run/kbi/system/<server>.sock`.
    System { server: String },
    /// An installed shared server: `/run/kbi/servers/<server>.sock`.
    Installed { server: String },
    /// A per-agent service: `/run/kbi/agents/<user>/<server>.sock`.
    PerAgent { server: String, user: String },
}

impl SessionTarget {
    pub fn server(&self) -> &str {
        match self {
            SessionTarget::System { server }
            | SessionTarget::Installed { server }
            | SessionTarget::PerAgent { server, .. } => server,
        }
    }
}

/// The servers agents can be routed to, with what the kernel needs to know
/// about each. Built by the driver from the shipped servers and the installed
/// manifests; listings come from the servers themselves (ADR-0015 d1, d2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    pub servers: BTreeMap<String, CatalogEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatalogEntry {
    /// One-line summary: the manifest's `description` (ADR-0019 d4).
    /// Untrusted; sanitized when assembled into KBI instructions.
    pub summary: Option<String>,
    /// The manifest's `skill://` resource. Defaults to
    /// `skill://<server>/SKILL.md`.
    pub skill_uri: Option<String>,
    /// The server's ring; shipped servers are Ring 0. Ring 2 has a smaller
    /// default session cap (ADR-0007 d5).
    pub ring: u8,
    /// A session cap raised by the server's approval record (ADR-0007 d5).
    pub max_sessions: Option<u32>,
}

impl Catalog {
    pub fn contains(&self, server: &str) -> bool {
        self.servers.contains_key(server)
    }
}

/// Timers the router asks the driver to run.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TimerId {
    /// The session must be ready before this fires.
    Connect(SessionId),
    /// The session has been idle since `generation`; release it if it still
    /// is (ADR-0007 d6).
    Idle { session: SessionId, generation: u64 },
    /// A target's reconnect cool-down is over (ADR-0007 d7).
    Backoff {
        owner: SessionOwner,
        target: SessionTarget,
    },
    /// Time to look up connected accounts again (ADR-0009 d12).
    PermissionRefresh,
}

/// Something that happened, delivered to the router.
#[derive(Debug)]
pub enum Input {
    /// An agent connected to `kernel.sock`.
    AgentConnected { conn: ConnId, peer: PeerInfo },
    /// The driver finished resolving an agent's permissions.
    PermissionsResolved {
        conn: ConnId,
        permissions: Permissions,
    },
    /// The driver could not resolve an agent's permissions.
    PermissionsFailed { conn: ConnId, reason: String },
    /// An account was looked up again, for every connection it has.
    PermissionsRefreshed {
        uid: u32,
        result: Result<Permissions, String>,
    },
    /// A message arrived from an agent connection.
    AgentMessage { conn: ConnId, message: Message },
    /// An agent connection sent input that is not a valid message.
    AgentMalformed { conn: ConnId, error: ParseError },
    /// An agent connection closed.
    AgentClosed { conn: ConnId, reason: CloseReason },
    /// A session's socket is connected.
    SessionConnected { session: SessionId },
    /// A session's socket could not be connected.
    SessionConnectFailed { session: SessionId, reason: String },
    /// A message arrived from a server session.
    SessionMessage {
        session: SessionId,
        message: Message,
    },
    /// A server session sent input that is not a valid message.
    SessionMalformed {
        session: SessionId,
        error: ParseError,
    },
    /// A server session closed.
    SessionClosed {
        session: SessionId,
        reason: CloseReason,
    },
    /// A timer the router started has fired.
    TimerFired { timer: TimerId },
    /// The set of installed servers changed, or was loaded at startup.
    CatalogUpdated { catalog: Catalog },
    /// tiers.yaml was loaded or changed.
    TiersUpdated { tiers: kbi_tiers::TierConfig },
    /// A server's cached listings, read at startup (ADR-0015 d2, d4).
    ListingCacheLoaded { server: String, document: Value },
}

/// Why a connection or session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseReason {
    /// The peer closed it, or an I/O error occurred.
    Eof,
    /// Its outgoing queue was full: the peer stopped reading (ADR-0017 d3).
    QueueFull,
    /// The router asked for it to be closed.
    Requested,
}

/// Where a message goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dest {
    Agent(ConnId),
    Session(SessionId),
}

/// Something the router decided, for the driver to carry out.
#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    /// Queue a message for a connection or session.
    Send { dest: Dest, message: Message },
    /// Resolve an agent's permissions from its account (off the router;
    /// ADR-0017 d4).
    ResolvePermissions { conn: ConnId, uid: u32 },
    /// Look up an account again, for all of its connections.
    RefreshPermissions { uid: u32 },
    /// Connect a new session.
    OpenSession {
        session: SessionId,
        target: SessionTarget,
    },
    /// Close a server session.
    CloseSession { session: SessionId },
    /// Close an agent connection.
    CloseAgent { conn: ConnId },
    /// Start a timer.
    StartTimer { timer: TimerId, after: Duration },
    /// Record a security decision, in order (ADR-0017 d5).
    Audit(AuditRecord),
    /// Replace a server's listing cache file (ADR-0015 d2).
    WriteListingCache { server: String, document: Value },
    /// Remove the listing cache of a server that is no longer installed.
    DeleteListingCache { server: String },
    /// A server's log message, for the journal.
    ServerLog {
        server: String,
        session: SessionId,
        /// An MCP level name.
        level: String,
        logger: Option<String>,
        data: Value,
    },
}

/// One audit record.
#[derive(Debug, Clone, PartialEq)]
pub struct AuditRecord {
    pub event: AuditEvent,
    /// Event-specific fields.
    pub detail: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditEvent {
    AgentConnected,
    AgentRefused,
    AgentClosed,
    MalformedInput,
    SessionOpened,
    SessionReady,
    SessionRefused,
    SessionFailed,
    SessionClosed,
    ServerRequestRefused,
    ResponseDropped,
    RequestDenied,
    RequestCancelled,
    NotificationDropped,
    ListingFailed,
    ListingTruncated,
    InvalidListingEntry,
    DuplicateName,
    NameCollision,
    PermissionsChanged,
    PermissionsLookupFailed,
    AgentRemoved,
}

impl AuditEvent {
    pub fn as_str(self) -> &'static str {
        match self {
            AuditEvent::AgentConnected => "agent-connected",
            AuditEvent::AgentRefused => "agent-refused",
            AuditEvent::AgentClosed => "agent-closed",
            AuditEvent::MalformedInput => "malformed-input",
            AuditEvent::SessionOpened => "session-opened",
            AuditEvent::SessionReady => "session-ready",
            AuditEvent::SessionRefused => "session-refused",
            AuditEvent::SessionFailed => "session-failed",
            AuditEvent::SessionClosed => "session-closed",
            AuditEvent::ServerRequestRefused => "server-request-refused",
            AuditEvent::ResponseDropped => "response-dropped",
            AuditEvent::RequestDenied => "request-denied",
            AuditEvent::RequestCancelled => "request-cancelled",
            AuditEvent::NotificationDropped => "notification-dropped",
            AuditEvent::ListingFailed => "listing-failed",
            AuditEvent::ListingTruncated => "listing-truncated",
            AuditEvent::InvalidListingEntry => "invalid-listing-entry",
            AuditEvent::DuplicateName => "duplicate-name",
            AuditEvent::NameCollision => "name-collision",
            AuditEvent::PermissionsChanged => "permissions-changed",
            AuditEvent::PermissionsLookupFailed => "permissions-lookup-failed",
            AuditEvent::AgentRemoved => "agent-removed",
        }
    }
}
