//! Agent connections: permission resolution and the agent-side handshake
//! (the kernel as MCP server).

use serde_json::{json, Value};

use super::PROTOCOL_VERSION;
use super::{AuditEvent, CloseReason, ConnId, Dest, Output, PeerInfo, Permissions, Router};
use crate::jsonrpc::parser::ParseError;
use crate::jsonrpc::types::{Message, Request, RpcError};
use crate::mcp::protocol;

/// Messages held while permissions are being resolved. A client that sends
/// more than this before the kernel has even identified it is closed.
const MAX_HELD_MESSAGES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AgentState {
    /// Waiting for the driver to resolve the account's permissions.
    Resolving,
    /// Waiting for `initialize`.
    AwaitingInitialize,
    /// `initialize` answered; waiting for `notifications/initialized`.
    Initialized,
    /// Fully initialized.
    Ready,
}

/// What the agent's client declared in `initialize` (used by ADR-0007 d10
/// and ADR-0014 d8 when server requests are relayed, Phase 11).
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct ClientInfo {
    pub sampling: bool,
    pub elicitation: bool,
    pub roots: bool,
    pub roots_list_changed: bool,
    pub requested_version: Option<String>,
    pub client_info: Value,
}

impl ClientInfo {
    fn from_params(params: &Value) -> Self {
        let caps = params.get("capabilities");
        let has = |name: &str| caps.and_then(|c| c.get(name)).is_some();
        ClientInfo {
            sampling: has("sampling"),
            elicitation: has("elicitation"),
            roots: has("roots"),
            roots_list_changed: caps
                .and_then(|c| c.get("roots"))
                .and_then(|r| r.get("listChanged"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            requested_version: params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .map(str::to_string),
            client_info: params.get("clientInfo").cloned().unwrap_or(Value::Null),
        }
    }
}

#[derive(Debug)]
pub(super) struct AgentConn {
    pub peer: PeerInfo,
    pub state: AgentState,
    pub permissions: Option<Permissions>,
    pub client: Option<ClientInfo>,
    /// Messages received before permissions were resolved, replayed after.
    pub held: Vec<Message>,
    /// The level this connection asked for with `logging/setLevel`.
    pub log_level: Option<super::logging::LogLevel>,
}

impl AgentConn {
    fn permissions(&self) -> Option<&Permissions> {
        self.permissions.as_ref()
    }

    /// Whether the agent may use `server`. Every agent has its own core-fs
    /// (ADR-0003 d1); other servers need `kbi-server-<name>` or full access.
    pub fn username(&self) -> Option<&str> {
        self.permissions().and_then(|p| p.username.as_deref())
    }

    pub fn may_use(&self, server: &str) -> bool {
        let Some(p) = self.permissions() else {
            return false;
        };
        p.full_access || server == "core-fs" || p.servers.contains(server)
    }

    /// Whether the agent may use exec-gated tools (ADR-0003 d5, ADR-0010 d18).
    pub fn has_exec(&self) -> bool {
        self.permissions().is_some_and(|p| p.full_access || p.exec)
    }
}

/// The capabilities the kernel advertises to agents. Only what is
/// implemented (ADR-0018 d1); grows as Phase 1 adds handlers.
pub fn advertised_capabilities() -> Value {
    json!({
        "tools": { "listChanged": true },
        "prompts": { "listChanged": true },
        "resources": { "subscribe": true, "listChanged": true },
        "completions": {},
        "logging": {},
    })
}

fn initialize_result(instructions: String) -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": advertised_capabilities(),
        "serverInfo": {
            "name": "kbi-kernel",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": instructions,
    })
}

impl Router {
    pub(super) fn agent_connected(&mut self, conn: ConnId, peer: PeerInfo) {
        self.audit(
            AuditEvent::AgentConnected,
            json!({ "conn": conn.to_string(), "uid": peer.uid, "pid": peer.pid }),
        );
        self.out.push(Output::ResolvePermissions {
            conn,
            uid: peer.uid,
        });
        self.agents.insert(
            conn,
            AgentConn {
                peer,
                state: AgentState::Resolving,
                permissions: None,
                client: None,
                held: Vec::new(),
                log_level: None,
            },
        );
    }

    pub(super) fn permissions_resolved(&mut self, conn: ConnId, permissions: Permissions) {
        let Some(agent) = self.agents.get_mut(&conn) else {
            return;
        };
        if agent.state != AgentState::Resolving {
            return;
        }
        agent.permissions = Some(permissions);
        agent.state = AgentState::AwaitingInitialize;
        let held = std::mem::take(&mut agent.held);
        self.arm_refresh();
        for message in held {
            self.agent_message(conn, message);
        }
    }

    pub(super) fn permissions_failed(&mut self, conn: ConnId, reason: String) {
        if let Some(agent) = self.agents.remove(&conn) {
            self.audit(
                AuditEvent::AgentRefused,
                json!({ "conn": conn.to_string(), "uid": agent.peer.uid, "reason": reason }),
            );
            self.out.push(Output::CloseAgent { conn });
        }
    }

    pub(super) fn agent_message(&mut self, conn: ConnId, message: Message) {
        let Some(agent) = self.agents.get_mut(&conn) else {
            return;
        };
        if agent.state == AgentState::Resolving {
            if agent.held.len() >= MAX_HELD_MESSAGES {
                self.audit(
                    AuditEvent::AgentRefused,
                    json!({ "conn": conn.to_string(), "reason": "too many messages before identification" }),
                );
                self.agents.remove(&conn);
                self.out.push(Output::CloseAgent { conn });
            } else {
                agent.held.push(message);
            }
            return;
        }
        match message {
            Message::Request(req) => self.agent_request(conn, req),
            Message::Notification(n) => match n.method.as_str() {
                protocol::NOTIF_INITIALIZED => {
                    if let Some(agent) = self.agents.get_mut(&conn) {
                        if agent.state == AgentState::Initialized {
                            agent.state = AgentState::Ready;
                        }
                    }
                }
                protocol::NOTIF_CANCELLED => self.agent_cancelled(conn, n.params.as_ref()),
                _ => {}
            },
            Message::Response(resp) => {
                // No requests are relayed to agents before Phase 11, so no
                // response can match one (ADR-0007 d16).
                self.audit(
                    AuditEvent::ResponseDropped,
                    json!({ "conn": conn.to_string(), "id": resp.id, "reason": "no matching request" }),
                );
            }
        }
    }

    fn agent_request(&mut self, conn: ConnId, req: Request) {
        let dest = Dest::Agent(conn);
        let state = self.agents[&conn].state;
        match req.method.as_str() {
            protocol::METHOD_PING => self.respond(dest, req.id, json!({})),
            protocol::METHOD_INITIALIZE => {
                if state != AgentState::AwaitingInitialize {
                    self.respond_error(
                        dest,
                        Some(req.id),
                        RpcError::invalid_request("already initialized"),
                    );
                    return;
                }
                let params = req.params.unwrap_or(Value::Null);
                if let Some(agent) = self.agents.get_mut(&conn) {
                    agent.client = Some(ClientInfo::from_params(&params));
                    agent.state = AgentState::Initialized;
                }
                let instructions = self.kbi_instructions(conn);
                self.respond(dest, req.id, initialize_result(instructions));
                self.prefetch_tier1(conn);
            }
            _ => {
                if state == AgentState::AwaitingInitialize {
                    self.respond_error(
                        dest,
                        Some(req.id),
                        RpcError::invalid_request("send initialize first"),
                    );
                } else {
                    self.route_agent_request(conn, req);
                }
            }
        }
    }

    pub(super) fn agent_malformed(&mut self, conn: ConnId, error: ParseError) {
        if !self.agents.contains_key(&conn) {
            return;
        }
        self.audit(
            AuditEvent::MalformedInput,
            json!({ "conn": conn.to_string(), "error": error.to_string() }),
        );
        if let Some(resp) = error.error_response() {
            self.send(Dest::Agent(conn), Message::Response(resp));
        }
    }

    pub(super) fn agent_closed(&mut self, conn: ConnId, reason: CloseReason) {
        if self.agents.contains_key(&conn) {
            self.cancel_agent_requests(conn);
            self.release_subscriptions(conn);
            let agent = self.agents.remove(&conn).expect("checked above");
            // Its level no longer counts towards the account's.
            if agent.log_level.is_some() {
                self.sync_account_log_level(agent.peer.uid);
            }
            self.audit(
                AuditEvent::AgentClosed,
                json!({ "conn": conn.to_string(), "uid": agent.peer.uid, "reason": format!("{reason:?}") }),
            );
        }
    }
}
