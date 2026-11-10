//! Server sessions: opening, the server-side handshake (the kernel as MCP
//! client), and failure (ADR-0007 d1, d6, d7; ADR-0018 d14).

use serde_json::{json, Value};

use super::instructions::cap_server_instructions;
use super::table::ListKind;
use super::{
    AuditEvent, CloseReason, ConnId, Dest, Output, Router, SessionId, SessionOwner, SessionTarget,
    TimerId, PROTOCOL_VERSION,
};
use crate::jsonrpc::parser::ParseError;
use crate::jsonrpc::types::{Message, Request, RequestId, Response, RpcError};
use crate::mcp::protocol;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SessionState {
    /// The server is at its session cap; waiting for a slot (ADR-0007 d5).
    WaitingForSlot,
    /// The driver is connecting the socket.
    Connecting,
    /// `initialize` sent; waiting for its response.
    Initializing { init_id: RequestId },
    /// Ready for requests.
    Ready,
}

/// Who sent a request that is waiting for, or travelling through, a session.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Origin {
    /// Forwarded for an agent; the response goes back under its own ID.
    Agent {
        conn: ConnId,
        original_id: RequestId,
    },
    /// The `resources/read` behind an agent's `read_skill` call; the response
    /// is turned into the meta-tool's result.
    Skill {
        conn: ConnId,
        original_id: RequestId,
        server: String,
    },
    /// A page of a server's listing, fetched by the kernel.
    Listing { server: String, kind: ListKind },
    /// Sent by the kernel for its own bookkeeping, such as releasing a
    /// subscription; the response is ignored.
    Internal,
}

impl Origin {
    /// The agent request this stands for, if any.
    pub fn agent(&self) -> Option<(ConnId, &RequestId)> {
        match self {
            Origin::Agent { conn, original_id }
            | Origin::Skill {
                conn, original_id, ..
            } => Some((*conn, original_id)),
            Origin::Listing { .. } | Origin::Internal => None,
        }
    }
}

#[derive(Debug)]
pub(super) struct Session {
    pub owner: SessionOwner,
    pub target: SessionTarget,
    pub state: SessionState,
    /// The MCP revision the server negotiated.
    pub revision: Option<String>,
    pub server_info: Value,
    pub capabilities: Value,
    /// The server's own `instructions`, returned on demand (ADR-0019 d8).
    pub instructions: Option<String>,
    /// Requests waiting for the session to become ready. Their origins are
    /// recorded in the router's in-flight table.
    pub queued: Vec<Request>,
    /// Bumped on every use; an idle timer for an older generation is stale.
    pub generation: u64,
    /// The router's use clock at the last use, for eviction order.
    pub last_used: u64,
    /// An idle timer is running for the current generation.
    pub idle_armed: bool,
    /// The log level last sent to the server.
    pub log_level: Option<super::logging::LogLevel>,
}

/// Client capabilities the kernel advertises to a server. Sampling,
/// elicitation and roots are relayed from Phase 11 (ADR-0007 d10); until then
/// nothing is advertised, and server requests for them are refused.
fn client_capabilities(_owner: &SessionOwner) -> Value {
    json!({})
}

impl Router {
    /// The session for (owner, target), opening one if none exists. Fails
    /// while the target is cooling down after a failure (ADR-0007 d7).
    pub(super) fn ensure_session(
        &mut self,
        owner: SessionOwner,
        target: SessionTarget,
    ) -> Result<SessionId, String> {
        let key = (owner.clone(), target.clone());
        if let Some(id) = self.session_index.get(&key) {
            return Ok(*id);
        }
        if let Some(reason) = self.cooling(&owner, &target) {
            return Err(reason);
        }
        // At the cap: evict the least recently used idle session, or wait
        // for a slot (ADR-0007 d5).
        if self.at_cap(&target) {
            if let Some(victim) = self.lru_idle(target.server()) {
                self.release_session(victim, "evicted for a new session (session cap)");
            }
        }
        let waiting = self.at_cap(&target);
        let id = SessionId(self.next_session);
        self.next_session += 1;
        self.session_index.insert(key, id);
        self.audit(
            AuditEvent::SessionOpened,
            json!({ "session": id.to_string(), "owner": owner_label(&owner), "target": target_label(&target), "waiting_for_slot": waiting }),
        );
        self.sessions.insert(
            id,
            Session {
                owner,
                target: target.clone(),
                state: if waiting {
                    SessionState::WaitingForSlot
                } else {
                    SessionState::Connecting
                },
                revision: None,
                server_info: Value::Null,
                capabilities: Value::Null,
                instructions: None,
                queued: Vec::new(),
                generation: 0,
                last_used: 0,
                idle_armed: false,
                log_level: None,
            },
        );
        if !waiting {
            self.out.push(Output::OpenSession {
                session: id,
                target,
            });
        }
        self.out.push(Output::StartTimer {
            timer: TimerId::Connect(id),
            after: self.settings.connect_timeout,
        });
        Ok(id)
    }

    pub(super) fn session_connected(&mut self, session: SessionId) {
        let Some(s) = self.sessions.get(&session) else {
            return;
        };
        if s.state != SessionState::Connecting {
            return;
        }
        let caps = client_capabilities(&s.owner);
        let init_id = self.next_request_id();
        if let Some(s) = self.sessions.get_mut(&session) {
            s.state = SessionState::Initializing {
                init_id: init_id.clone(),
            };
        }
        self.request(
            Dest::Session(session),
            init_id,
            protocol::METHOD_INITIALIZE,
            Some(json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": caps,
                "clientInfo": { "name": "kbi-kernel", "version": env!("CARGO_PKG_VERSION") },
            })),
        );
    }

    pub(super) fn session_message(&mut self, session: SessionId, message: Message) {
        let Some(s) = self.sessions.get(&session) else {
            return;
        };
        let state = s.state.clone();
        match message {
            Message::Response(resp) => match state {
                SessionState::Initializing { init_id } if resp.id.as_ref() == Some(&init_id) => {
                    self.initialize_response(session, resp)
                }
                _ => self.route_server_response(session, resp),
            },
            Message::Request(req) => self.server_request(session, req),
            Message::Notification(n) => self.route_server_notification(session, n),
        }
    }

    fn initialize_response(&mut self, session: SessionId, resp: Response) {
        if let Some(err) = resp.error {
            let reason = format!("initialize failed: {} ({})", err.message, err.code);
            self.session_failed(session, &reason, true);
            return;
        }
        let result = resp.result.unwrap_or(Value::Null);
        let revision = result
            .get("protocolVersion")
            .and_then(Value::as_str)
            .map(str::to_string);
        if revision.as_deref() != Some(PROTOCOL_VERSION) {
            // ADR-0018 d14: unsupported revision closes the session, with a reason.
            let server = self.sessions[&session].target.server().to_string();
            let speaks = revision.as_deref().unwrap_or("no revision");
            let reason =
                format!("server {server} speaks MCP {speaks}; KBI supports {PROTOCOL_VERSION}");
            self.audit(
                AuditEvent::SessionRefused,
                json!({ "session": session.to_string(), "server": server, "revision": revision, "supported": PROTOCOL_VERSION }),
            );
            self.session_failed(session, &reason, true);
            return;
        }
        let Some(s) = self.sessions.get_mut(&session) else {
            return;
        };
        s.revision = revision;
        s.server_info = result.get("serverInfo").cloned().unwrap_or(Value::Null);
        s.capabilities = result.get("capabilities").cloned().unwrap_or(Value::Null);
        s.instructions = result
            .get("instructions")
            .and_then(Value::as_str)
            .map(str::to_string);
        s.state = SessionState::Ready;
        let queued = std::mem::take(&mut s.queued);
        let server = s.target.server().to_string();
        // Returned with the server's on-demand material (ADR-0019 d8, d9).
        match s.instructions.as_deref() {
            Some(text) => {
                let capped = cap_server_instructions(text);
                self.server_instructions.insert(server.clone(), capped);
            }
            None => {
                self.server_instructions.remove(&server);
            }
        }

        self.notify(Dest::Session(session), protocol::NOTIF_INITIALIZED, None);
        self.audit(
            AuditEvent::SessionReady,
            json!({ "session": session.to_string(), "server": server, "revision": PROTOCOL_VERSION }),
        );
        let s = &self.sessions[&session];
        self.backoff.remove(&(s.owner.clone(), s.target.clone()));
        self.flush_queue(session, queued);
        self.refresh_cached(session);
        self.sync_session_log_level(session);
        self.check_idle(session);
    }

    /// Requests from a server to the kernel. Only `ping` is answered before
    /// Phase 11; sampling, elicitation and roots are refused and audited.
    fn server_request(&mut self, session: SessionId, req: Request) {
        let dest = Dest::Session(session);
        if req.method == protocol::METHOD_PING {
            self.respond(dest, req.id, json!({}));
            return;
        }
        self.audit(
            AuditEvent::ServerRequestRefused,
            json!({ "session": session.to_string(), "method": req.method, "reason": "not supported by this kernel" }),
        );
        self.respond_error(dest, Some(req.id), RpcError::method_not_found(req.method));
    }

    pub(super) fn session_malformed(&mut self, session: SessionId, error: ParseError) {
        if !self.sessions.contains_key(&session) {
            return;
        }
        self.audit(
            AuditEvent::MalformedInput,
            json!({ "session": session.to_string(), "error": error.to_string() }),
        );
        if let Some(resp) = error.error_response() {
            self.send(Dest::Session(session), Message::Response(resp));
        }
    }

    pub(super) fn session_closed(&mut self, session: SessionId, reason: CloseReason) {
        if self.sessions.contains_key(&session) {
            self.audit(
                AuditEvent::SessionClosed,
                json!({ "session": session.to_string(), "reason": format!("{reason:?}") }),
            );
            self.session_failed(session, "session closed", false);
        }
    }

    pub(super) fn connect_timeout(&mut self, session: SessionId) {
        let Some(s) = self.sessions.get(&session) else {
            return;
        };
        match s.state {
            SessionState::Ready => {}
            SessionState::WaitingForSlot => {
                let server = s.target.server().to_string();
                let reason = format!(
                    "no free session: the {} sessions allowed to {server} are all busy",
                    self.session_cap(&server)
                );
                self.session_failed(session, &reason, false);
            }
            _ => self.session_failed(session, "connect timeout", true),
        }
    }

    /// Remove a session and fail every request waiting on it. `close` asks
    /// the driver to close the socket, when it may still be open.
    pub(super) fn session_failed(&mut self, session: SessionId, reason: &str, close: bool) {
        let Some(s) = self.sessions.remove(&session) else {
            return;
        };
        self.session_index
            .remove(&(s.owner.clone(), s.target.clone()));
        let server = s.target.server().to_string();
        self.audit(
            AuditEvent::SessionFailed,
            json!({ "session": session.to_string(), "server": server, "reason": reason, "queued": s.queued.len() }),
        );
        // Subscriptions end with the session (ADR-0007 d19).
        self.subscriptions.retain(|(sid, _), _| *sid != session);
        self.fail_session_requests(session, &server, reason);
        if close {
            self.out.push(Output::CloseSession { session });
        }
        // A session that never became ready cools its target down. A ready
        // session that ends, and one that only waited for a slot, do not.
        if matches!(
            s.state,
            SessionState::Connecting | SessionState::Initializing { .. }
        ) {
            self.record_failure(s.owner.clone(), s.target.clone(), reason);
        }
        self.promote_waiting(&s.target);
    }
}

fn owner_label(owner: &SessionOwner) -> String {
    match owner {
        SessionOwner::Agent(uid) => format!("uid:{uid}"),
        SessionOwner::Control => "control".into(),
    }
}

fn target_label(target: &SessionTarget) -> String {
    match target {
        SessionTarget::System { server } => format!("system:{server}"),
        SessionTarget::Installed { server } => format!("installed:{server}"),
        SessionTarget::PerAgent { server, user } => format!("per-agent:{server}@{user}"),
    }
}
