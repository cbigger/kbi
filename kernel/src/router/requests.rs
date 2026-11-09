//! Requests in flight between agents and servers: routing, ID rewriting,
//! responses, cancellation and progress (ADR-0007 d7, d16, d17, d18).
//!
//! Every request the kernel forwards gets a fresh kernel ID and an
//! [`InFlight`] record naming the session it went to and who sent it.
//! Anything a server sends back is accepted only for requests on that same
//! session; anything else is dropped and audited.

use serde_json::{json, Value};

use super::discovery::is_meta_tool;
use super::errors::{permission_denied, unavailable, unknown_tool};
use super::session::{Origin, SessionState};
use super::table::ToolRoute;
use super::{AuditEvent, ConnId, Dest, Router, SessionId};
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
        if let Some((conn, original_id)) = origin.agent() {
            self.agent_requests
                .insert((conn, original_id.clone()), kernel_id.clone());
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
        if let Some((conn, original_id)) = entry.origin.agent() {
            let key = (conn, original_id.clone());
            if self.agent_requests.get(&key) == Some(kernel_id) {
                self.agent_requests.remove(&key);
            }
        }
        Some(entry)
    }

    // ── agent → server ──────────────────────────────────────────────────────

    /// Route an agent request after `initialize`.
    pub(super) fn route_agent_request(&mut self, conn: ConnId, req: Request) {
        if self.agent_requests.contains_key(&(conn, req.id.clone()))
            || self.is_pending(conn, &req.id)
        {
            let error = RpcError::invalid_request("a request with this id is already in progress");
            return self.respond_error(Dest::Agent(conn), Some(req.id), error);
        }
        match req.method.as_str() {
            protocol::METHOD_TOOLS_LIST => self.agent_tools_list(conn, req),
            protocol::METHOD_TOOLS_CALL => self.route_tool_call(conn, req),
            method => {
                let error = RpcError::method_not_found(method);
                self.respond_error(Dest::Agent(conn), Some(req.id), error);
            }
        }
    }

    /// Resolve a wire name: the routing table first; for an installed server
    /// whose listing has no entry, the fallback split (ADR-0013 d10).
    fn resolve_tool(&self, wire: &str) -> Option<ToolRoute> {
        let route = match self.table.tool(wire) {
            Some(route) => route.clone(),
            None => {
                let (server, original) = self.settings.wire.split_fallback(wire)?;
                ToolRoute {
                    server: server.to_string(),
                    original: original.to_string(),
                }
            }
        };
        self.catalog.contains(&route.server).then_some(route)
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
        if is_meta_tool(&wire) {
            let args = req
                .params
                .as_ref()
                .and_then(|p| p.get("arguments"))
                .cloned()
                .unwrap_or_else(|| json!({}));
            return self.meta_tool_call(conn, req.id, &wire, args);
        }
        let Some(route) = self.resolve_tool(&wire) else {
            self.respond_error(dest, Some(req.id), unknown_tool(&wire));
            return;
        };
        let agent = &self.agents[&conn];
        let uid = agent.peer.uid;
        let hidden = self.tiers.is_hidden(&route.server, &route.original);
        let denial = if !agent.may_use(&route.server) {
            Some(format!("no access to server {}", route.server))
        } else if hidden {
            Some(format!("{wire} is hidden by tiers.yaml"))
        } else if self.requires_exec(&route.server, &route.original) && !agent.has_exec() {
            Some(format!("{wire} requires exec"))
        } else {
            None
        };
        if let Some(reason) = denial {
            self.audit(
                AuditEvent::RequestDenied,
                json!({ "conn": conn.to_string(), "uid": uid, "tool": wire, "reason": reason }),
            );
            // Hidden tools are neither listed nor callable (ADR-0015 d8): to
            // the agent they do not exist.
            let error = if hidden {
                unknown_tool(&wire)
            } else {
                permission_denied(&reason)
            };
            self.respond_error(dest, Some(req.id), error);
            return;
        }
        let session = match self.agent_session(conn, &route.server) {
            Ok(session) => session,
            Err(reason) => {
                let error = unavailable(&route.server, &reason);
                return self.respond_error(dest, Some(req.id), error);
            }
        };

        let mut params = req.params.unwrap_or_else(|| json!({}));
        params["name"] = json!(route.original);
        let kernel_id = self.next_request_id();
        let request = Request::new(kernel_id, protocol::METHOD_TOOLS_CALL, Some(params));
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
        if self.drop_pending(conn, Some(&original_id)) {
            self.audit(
                AuditEvent::RequestCancelled,
                json!({ "conn": conn.to_string(), "id": original_id, "by": "agent" }),
            );
        } else if let Some(kernel_id) = self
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
                let agent = self
                    .in_flight
                    .get(kernel_id)
                    .and_then(|e| e.origin.agent().map(|(c, id)| (c, id.clone())));
                if let Some(key) = agent {
                    self.agent_requests.remove(&key);
                }
            }
        }
    }

    /// An agent connection closed: cancel everything it had in flight and
    /// forget what was waiting for listings.
    pub(super) fn cancel_agent_requests(&mut self, conn: ConnId) {
        self.drop_pending(conn, None);
        let ids: Vec<RequestId> = self
            .in_flight
            .iter()
            .filter(|(_, e)| e.origin.agent().is_some_and(|(c, _)| c == conn))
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
            Origin::Skill {
                conn,
                original_id,
                server,
            } => {
                if self.agents.contains_key(&conn) {
                    self.skill_response(conn, original_id, &server, resp);
                }
            }
            Origin::Listing { server } => self.listing_response(server, resp),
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
            match entry.origin {
                Origin::Agent { conn, original_id }
                | Origin::Skill {
                    conn, original_id, ..
                } => {
                    if self.agents.contains_key(&conn) {
                        self.respond_error(
                            Dest::Agent(conn),
                            Some(original_id),
                            unavailable(server, reason),
                        );
                    }
                }
                Origin::Listing { server } => self.fetch_failed(&server, reason),
            }
        }
    }
}
