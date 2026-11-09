//! Requests in flight between agents and servers: routing, ID rewriting,
//! responses, cancellation and progress (ADR-0007 d7, d16, d17, d18).
//!
//! Every request the kernel forwards gets a fresh kernel ID and an
//! [`InFlight`] record naming the session it went to and who sent it.
//! Anything a server sends back is accepted only for requests on that same
//! session; anything else is dropped and audited.

use serde_json::{json, Value};

use super::errors::{permission_denied, unavailable, unknown_tool};
use super::session::{Origin, SessionState};
use super::{target_for, AuditEvent, ConnId, Dest, Router, SessionId, SessionOwner};
use crate::jsonrpc::types::{Message, Notification, Request, RequestId, Response, RpcError};
use crate::mcp::protocol;

/// Core-fs tools that require exec. Compiled in; `tiers.yaml` cannot remove
/// this gate (ADR-0010 d18).
const EXEC_GATED: &[(&str, &str)] = &[("core-fs", "write_file"), ("core-fs", "execute_command")];

pub fn is_exec_gated(server: &str, tool: &str) -> bool {
    EXEC_GATED.contains(&(server, tool))
}

/// A request the kernel has forwarded, or queued for forwarding.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct InFlight {
    pub session: SessionId,
    pub origin: Origin,
    pub method: String,
    /// The agent's own progress token, restored on progress notifications.
    pub agent_progress_token: Option<Value>,
    /// The token the kernel substituted, as a string key.
    pub progress_key: Option<String>,
    /// Cancelled by the agent; any response is ignored.
    pub cancelled: bool,
}

/// Kernel request IDs in the order they were issued, so outputs are
/// deterministic.
fn in_order(mut ids: Vec<RequestId>) -> Vec<RequestId> {
    ids.sort_by_key(|id| match id {
        RequestId::Number(n) => (0, *n, String::new()),
        RequestId::String(s) => (1, 0, s.clone()),
    });
    ids
}

/// A progress token as a map key: strings as-is, integers in decimal.
fn token_key(token: &Value) -> Option<String> {
    match token {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) if n.is_i64() || n.is_u64() => Some(n.to_string()),
        _ => None,
    }
}

impl Router {
    /// Forward a request on a session, registering it as in flight.
    ///
    /// For agent requests, a `_meta.progressToken` is replaced by a kernel
    /// token that is valid only on this session (ADR-0007 d17).
    pub(super) fn submit(&mut self, session: SessionId, mut request: Request, origin: Origin) {
        let Some(s) = self.sessions.get_mut(&session) else {
            return;
        };
        let kernel_id = request.id.clone();
        let mut agent_progress_token = None;
        let mut progress_key = None;
        if matches!(origin, Origin::Agent { .. }) {
            let token = request
                .params
                .as_mut()
                .and_then(|p| p.get_mut("_meta"))
                .and_then(|m| m.get_mut("progressToken"));
            if let Some(token) = token {
                let key = format!("kbi-p{kernel_id}");
                agent_progress_token = Some(std::mem::replace(token, json!(key)));
                progress_key = Some(key);
            }
        }
        let ready = s.state == SessionState::Ready;
        if ready {
            self.send(Dest::Session(session), Message::Request(request.clone()));
        } else {
            s.queued.push(request.clone());
        }
        if let Some(key) = &progress_key {
            self.progress
                .insert((session, key.clone()), kernel_id.clone());
        }
        if let Origin::Agent { conn, original_id } = &origin {
            self.agent_requests
                .insert((*conn, original_id.clone()), kernel_id.clone());
        }
        self.in_flight.insert(
            kernel_id,
            InFlight {
                session,
                origin,
                method: request.method,
                agent_progress_token,
                progress_key,
                cancelled: false,
            },
        );
    }

    /// Forget an in-flight request and its indexes.
    fn forget(&mut self, kernel_id: &RequestId) -> Option<InFlight> {
        let entry = self.in_flight.remove(kernel_id)?;
        if let Some(key) = &entry.progress_key {
            self.progress.remove(&(entry.session, key.clone()));
        }
        if let Origin::Agent { conn, original_id } = &entry.origin {
            if self.agent_requests.get(&(*conn, original_id.clone())) == Some(kernel_id) {
                self.agent_requests.remove(&(*conn, original_id.clone()));
            }
        }
        Some(entry)
    }

    // ── agent → server ──────────────────────────────────────────────────────

    /// Route an agent request that is not handled by the kernel itself.
    pub(super) fn route_agent_request(&mut self, conn: ConnId, req: Request) {
        match req.method.as_str() {
            protocol::METHOD_TOOLS_CALL => self.route_tool_call(conn, req),
            method => {
                let error = RpcError::method_not_found(method);
                self.respond_error(Dest::Agent(conn), Some(req.id), error);
            }
        }
    }

    fn route_tool_call(&mut self, conn: ConnId, req: Request) {
        let dest = Dest::Agent(conn);
        let Some(wire) = req
            .params
            .as_ref()
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            self.respond_error(
                dest,
                Some(req.id),
                RpcError::invalid_params("missing tool name"),
            );
            return;
        };
        let Some(route) = self.table.tool(&wire).cloned() else {
            self.respond_error(dest, Some(req.id), unknown_tool(&wire));
            return;
        };
        let agent = &self.agents[&conn];
        let uid = agent.peer.uid;
        let denial = if !agent.may_use(&route.server) {
            Some(format!("no access to server {}", route.server))
        } else if is_exec_gated(&route.server, &route.original) && !agent.has_exec() {
            Some(format!("{wire} requires exec"))
        } else {
            None
        };
        if let Some(reason) = denial {
            self.audit(
                AuditEvent::RequestDenied,
                json!({ "conn": conn.to_string(), "uid": uid, "tool": wire, "reason": reason }),
            );
            self.respond_error(dest, Some(req.id), permission_denied(&reason));
            return;
        }
        if self.agent_requests.contains_key(&(conn, req.id.clone())) {
            self.respond_error(
                dest,
                Some(req.id),
                RpcError::invalid_request("a request with this id is already in progress"),
            );
            return;
        }
        let user = agent.permissions.as_ref().and_then(|p| p.username.clone());
        let target = target_for(&route.server, user.as_deref().unwrap_or_default());
        if matches!(target, super::SessionTarget::PerAgent { .. }) && user.is_none() {
            self.respond_error(
                dest,
                Some(req.id),
                unavailable(
                    &route.server,
                    "this account has no username for its per-agent instance",
                ),
            );
            return;
        }

        let mut params = req.params.unwrap_or_else(|| json!({}));
        params["name"] = json!(route.original);
        let kernel_id = self.next_request_id();
        let request = Request::new(kernel_id, protocol::METHOD_TOOLS_CALL, Some(params));
        let session = self.ensure_session(SessionOwner::Agent(uid), target);
        self.submit(
            session,
            request,
            Origin::Agent {
                conn,
                original_id: req.id,
            },
        );
    }

    /// `notifications/cancelled` from an agent (ADR-0007 d18).
    pub(super) fn agent_cancelled(&mut self, conn: ConnId, params: Option<&Value>) {
        let Some(original_id) = params
            .and_then(|p| p.get("requestId"))
            .and_then(|v| serde_json::from_value::<RequestId>(v.clone()).ok())
        else {
            return;
        };
        let reason = params
            .and_then(|p| p.get("reason"))
            .cloned()
            .unwrap_or(Value::Null);
        if let Some(kernel_id) = self
            .agent_requests
            .get(&(conn, original_id.clone()))
            .cloned()
        {
            self.audit(
                AuditEvent::RequestCancelled,
                json!({ "conn": conn.to_string(), "id": original_id, "by": "agent" }),
            );
            self.cancel_in_flight(&kernel_id, reason);
        }
    }

    /// Cancel a forwarded request: drop it from its session's queue if it was
    /// never sent, otherwise tell the server and ignore any response.
    pub(super) fn cancel_in_flight(&mut self, kernel_id: &RequestId, reason: Value) {
        let Some(entry) = self.in_flight.get(kernel_id) else {
            return;
        };
        let session = entry.session;
        let queued_pos = self
            .sessions
            .get(&session)
            .and_then(|s| s.queued.iter().position(|q| &q.id == kernel_id));
        match queued_pos {
            Some(pos) => {
                if let Some(s) = self.sessions.get_mut(&session) {
                    s.queued.remove(pos);
                }
                self.forget(kernel_id);
            }
            None => {
                let mut params = json!({ "requestId": kernel_id });
                if !reason.is_null() {
                    params["reason"] = reason;
                }
                self.notify(
                    Dest::Session(session),
                    protocol::NOTIF_CANCELLED,
                    Some(params),
                );
                if let Some(entry) = self.in_flight.get_mut(kernel_id) {
                    entry.cancelled = true;
                }
                // The agent no longer expects anything under its original id.
                if let Some(Origin::Agent { conn, original_id }) =
                    self.in_flight.get(kernel_id).map(|e| e.origin.clone())
                {
                    self.agent_requests.remove(&(conn, original_id));
                }
            }
        }
    }

    /// An agent connection closed: cancel everything it had in flight.
    pub(super) fn cancel_agent_requests(&mut self, conn: ConnId) {
        let ids: Vec<RequestId> = self
            .in_flight
            .iter()
            .filter(|(_, e)| matches!(&e.origin, Origin::Agent { conn: c, .. } if *c == conn))
            .map(|(id, _)| id.clone())
            .collect();
        for id in in_order(ids) {
            self.cancel_in_flight(&id, json!("client disconnected"));
        }
    }

    // ── server → agent ──────────────────────────────────────────────────────

    /// A response from a server for a forwarded request.
    pub(super) fn route_server_response(&mut self, session: SessionId, resp: Response) {
        let drop = |r: &mut Router, reason: &str| {
            r.audit(
                AuditEvent::ResponseDropped,
                json!({ "session": session.to_string(), "id": resp.id, "reason": reason }),
            );
        };
        let Some(kernel_id) = resp.id.clone() else {
            drop(self, "null id");
            return;
        };
        match self.in_flight.get(&kernel_id) {
            None => return drop(self, "no matching request"),
            Some(e) if e.session != session => {
                return drop(self, "request belongs to another session")
            }
            Some(_) => {}
        }
        let entry = self.forget(&kernel_id).expect("checked above");
        if entry.cancelled {
            return;
        }
        match entry.origin {
            Origin::Agent { conn, original_id } => {
                if self.agents.contains_key(&conn) {
                    let forwarded = Response {
                        id: Some(original_id),
                        ..resp
                    };
                    self.send(Dest::Agent(conn), Message::Response(forwarded));
                }
            }
            Origin::Kernel => {}
        }
    }

    /// A notification from a server. Progress and cancellation are accepted
    /// only for state owned by this session (ADR-0007 d17).
    pub(super) fn route_server_notification(&mut self, session: SessionId, n: Notification) {
        match n.method.as_str() {
            protocol::NOTIF_PROGRESS => self.server_progress(session, n),
            protocol::NOTIF_CANCELLED => {
                // Only requests the server sent to the kernel can be cancelled
                // by the server; none exist before Phase 11.
                self.audit(
                    AuditEvent::NotificationDropped,
                    json!({ "session": session.to_string(), "method": n.method, "reason": "no matching request" }),
                );
            }
            _ => {}
        }
    }

    fn server_progress(&mut self, session: SessionId, n: Notification) {
        let key = n
            .params
            .as_ref()
            .and_then(|p| p.get("progressToken"))
            .and_then(token_key);
        let entry = key
            .as_ref()
            .and_then(|k| self.progress.get(&(session, k.clone())))
            .and_then(|id| self.in_flight.get(id))
            .filter(|e| e.session == session && !e.cancelled)
            .cloned();
        let Some(InFlight {
            origin: Origin::Agent { conn, .. },
            agent_progress_token: Some(token),
            ..
        }) = entry
        else {
            self.audit(
                AuditEvent::NotificationDropped,
                json!({ "session": session.to_string(), "method": n.method, "reason": "progress token not owned by this session" }),
            );
            return;
        };
        let mut params = n.params.unwrap_or_else(|| json!({}));
        params["progressToken"] = token;
        self.notify(Dest::Agent(conn), protocol::NOTIF_PROGRESS, Some(params));
    }

    /// A session ended: fail everything in flight on it (ADR-0007 d7).
    pub(super) fn fail_session_requests(&mut self, session: SessionId, server: &str, reason: &str) {
        let ids: Vec<RequestId> = self
            .in_flight
            .iter()
            .filter(|(_, e)| e.session == session)
            .map(|(id, _)| id.clone())
            .collect();
        for id in in_order(ids) {
            let Some(entry) = self.forget(&id) else {
                continue;
            };
            if entry.cancelled {
                continue;
            }
            if let Origin::Agent { conn, original_id } = entry.origin {
                if self.agents.contains_key(&conn) {
                    self.respond_error(
                        Dest::Agent(conn),
                        Some(original_id),
                        unavailable(server, reason),
                    );
                }
            }
        }
    }
}
