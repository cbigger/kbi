//! Server sessions: opening, the server-side handshake (the kernel as MCP
//! client), and failure (ADR-0007 d1, d6, d7; ADR-0018 d14).

use serde_json::{json, Value};

use super::{
    unavailable, AuditEvent, CloseReason, ConnId, Dest, Output, Router, SessionId, SessionOwner,
    SessionTarget, TimerId, PROTOCOL_VERSION,
};
use crate::jsonrpc::parser::ParseError;
use crate::jsonrpc::types::{Message, Request, RequestId, Response, RpcError};
use crate::mcp::protocol;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SessionState {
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
    Agent {
        conn: ConnId,
        original_id: RequestId,
    },
    Kernel,
}

/// A request waiting for its session to become ready.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Queued {
    pub request: Request,
    pub origin: Origin,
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
    pub queued: Vec<Queued>,
}

/// Client capabilities the kernel advertises to a server. Sampling,
/// elicitation and roots are relayed from Phase 11 (ADR-0007 d10); until then
/// nothing is advertised, and server requests for them are refused.
fn client_capabilities(_owner: &SessionOwner) -> Value {
    json!({})
}

impl Router {
    /// The session for (owner, target), opening one if none exists.
    pub(super) fn ensure_session(
        &mut self,
        owner: SessionOwner,
        target: SessionTarget,
    ) -> SessionId {
        let key = (owner.clone(), target.clone());
        if let Some(id) = self.session_index.get(&key) {
            return *id;
        }
        let id = SessionId(self.next_session);
        self.next_session += 1;
        self.session_index.insert(key, id);
        self.audit(
            AuditEvent::SessionOpened,
            json!({ "session": id.to_string(), "owner": owner_label(&owner), "target": target_label(&target) }),
        );
        self.sessions.insert(
            id,
            Session {
                owner,
                target: target.clone(),
                state: SessionState::Connecting,
                revision: None,
                server_info: Value::Null,
                capabilities: Value::Null,
                instructions: None,
                queued: Vec::new(),
            },
        );
        self.out.push(Output::OpenSession {
            session: id,
            target,
        });
        self.out.push(Output::StartTimer {
            timer: TimerId::Connect(id),
            after: self.settings.connect_timeout,
        });
        id
    }

    /// Send a request on a session now if it is ready, or queue it.
    pub(super) fn submit(&mut self, session: SessionId, request: Request, origin: Origin) {
        let Some(s) = self.sessions.get_mut(&session) else {
            return;
        };
        if s.state == SessionState::Ready {
            self.send(Dest::Session(session), Message::Request(request));
        } else {
            s.queued.push(Queued { request, origin });
        }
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
                _ => self.audit(
                    AuditEvent::ResponseDropped,
                    json!({ "session": session.to_string(), "id": resp.id, "reason": "no matching request" }),
                ),
            },
            Message::Request(req) => self.server_request(session, req),
            Message::Notification(_) => {}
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

        self.notify(Dest::Session(session), protocol::NOTIF_INITIALIZED, None);
        self.audit(
            AuditEvent::SessionReady,
            json!({ "session": session.to_string(), "server": server, "revision": PROTOCOL_VERSION }),
        );
        for q in queued {
            self.send(Dest::Session(session), Message::Request(q.request));
        }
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
        match self.sessions.get(&session) {
            Some(s) if s.state != SessionState::Ready => {
                self.session_failed(session, "connect timeout", true)
            }
            _ => {}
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
        for q in s.queued {
            if let Origin::Agent { conn, original_id } = q.origin {
                if self.agents.contains_key(&conn) {
                    self.respond_error(
                        Dest::Agent(conn),
                        Some(original_id),
                        unavailable(&server, reason),
                    );
                }
            }
        }
        if close {
            self.out.push(Output::CloseSession { session });
        }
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
