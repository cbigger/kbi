//! Resources, prompts and completion (ADR-0013 d12 to d16; ADR-0018 d2;
//! ADR-0007 d17, d19).
//!
//! Agents address resources by `kbi://<server>/<original URI>`. The prefix
//! is stripped on the way in, so a server only ever sees its own URIs, and
//! added on the way out. Subscriptions are per session: the server sees one
//! subscription per (session, URI), however many of the account's connections
//! asked for it, and updates go only to the connections that subscribed.

use serde_json::{json, Value};

use super::errors::{resource_not_found, unknown_prompt};
use super::session::Origin;
use super::table::{ListKind, Route};
use super::{AuditEvent, ConnId, Dest, Router, SessionId};
use crate::jsonrpc::types::{Notification, Request, RequestId, RpcError};
use crate::mcp::protocol;

fn param_str(req: &Request, field: &str) -> Option<String> {
    req.params
        .as_ref()
        .and_then(|p| p.get(field))
        .and_then(Value::as_str)
        .map(str::to_string)
}

impl Router {
    /// Reverse a `kbi://` URI to (server, original) for an installed server.
    fn resolve_uri(&self, uri: &str) -> Option<Route> {
        let (server, original) = kbi_names::uri::from_wire(&self.settings.resource_scheme, uri)?;
        self.catalog.contains(server).then(|| Route {
            server: server.to_string(),
            original: original.to_string(),
        })
    }

    /// Resolve and check a resource URI for `conn`. Errors go to the agent.
    fn resource_route(
        &mut self,
        conn: ConnId,
        id: &RequestId,
        uri: Option<String>,
    ) -> Option<Route> {
        let dest = Dest::Agent(conn);
        let Some(uri) = uri else {
            self.respond_error(
                dest,
                Some(id.clone()),
                RpcError::invalid_params("missing uri"),
            );
            return None;
        };
        let Some(route) = self.resolve_uri(&uri) else {
            self.respond_error(dest, Some(id.clone()), resource_not_found(&uri));
            return None;
        };
        if let Err(error) = self.check_access(conn, ListKind::Resources, &uri, &route) {
            self.respond_error(dest, Some(id.clone()), error);
            return None;
        }
        Some(route)
    }

    // ── resources ───────────────────────────────────────────────────────────

    pub(super) fn route_resource_read(&mut self, conn: ConnId, req: Request) {
        let Some(route) = self.resource_route(conn, &req.id, param_str(&req, "uri")) else {
            return;
        };
        let Some(session) = self.session_or_respond(conn, &req.id, &route.server) else {
            return;
        };
        let mut params = req.params.unwrap_or_else(|| json!({}));
        params["uri"] = json!(route.original);
        self.forward(
            conn,
            req.id,
            session,
            protocol::METHOD_RESOURCES_READ,
            params,
        );
    }

    pub(super) fn route_subscribe(&mut self, conn: ConnId, req: Request) {
        let Some(route) = self.resource_route(conn, &req.id, param_str(&req, "uri")) else {
            return;
        };
        let Some(session) = self.session_or_respond(conn, &req.id, &route.server) else {
            return;
        };
        let key = (session, route.original.clone());
        if let Some(conns) = self.subscriptions.get_mut(&key) {
            // Already subscribed on this session: count it here only.
            conns.insert(conn);
            return self.respond(Dest::Agent(conn), req.id, json!({}));
        }
        self.subscriptions.insert(key, [conn].into());
        let mut params = req.params.unwrap_or_else(|| json!({}));
        params["uri"] = json!(route.original);
        let kernel_id = self.forward(
            conn,
            req.id,
            session,
            protocol::METHOD_RESOURCES_SUBSCRIBE,
            params,
        );
        if let Some(entry) = self.in_flight.get_mut(&kernel_id) {
            entry.subscription = Some(route.original);
        }
    }

    /// Unsubscribing is idempotent: anything not subscribed is answered with
    /// success. The server is told only when the last connection leaves.
    pub(super) fn route_unsubscribe(&mut self, conn: ConnId, req: Request) {
        let Some(route) = self.resource_route(conn, &req.id, param_str(&req, "uri")) else {
            return;
        };
        let subscribed = self
            .existing_agent_session(conn, &route.server)
            .map(|s| (s, route.original.clone()))
            .filter(|k| self.subscriptions.get(k).is_some_and(|c| c.contains(&conn)));
        let Some(key) = subscribed else {
            return self.respond(Dest::Agent(conn), req.id, json!({}));
        };
        let session = key.0;
        let conns = self.subscriptions.get_mut(&key).expect("checked above");
        conns.remove(&conn);
        if !conns.is_empty() {
            return self.respond(Dest::Agent(conn), req.id, json!({}));
        }
        self.subscriptions.remove(&key);
        let mut params = req.params.unwrap_or_else(|| json!({}));
        params["uri"] = json!(route.original);
        self.forward(
            conn,
            req.id,
            session,
            protocol::METHOD_RESOURCES_UNSUBSCRIBE,
            params,
        );
    }

    /// The server refused a subscription: forget it for that connection.
    pub(super) fn subscription_failed(&mut self, session: SessionId, uri: &str, conn: ConnId) {
        let key = (session, uri.to_string());
        if let Some(conns) = self.subscriptions.get_mut(&key) {
            conns.remove(&conn);
            if conns.is_empty() {
                self.subscriptions.remove(&key);
            }
        }
    }

    /// An agent connection closed: release its subscriptions, unsubscribing
    /// on the server where it was the last subscriber.
    pub(super) fn release_subscriptions(&mut self, conn: ConnId) {
        let mut released = Vec::new();
        self.subscriptions.retain(|(session, uri), conns| {
            if conns.remove(&conn) && conns.is_empty() {
                released.push((*session, uri.clone()));
                return false;
            }
            true
        });
        for (session, uri) in released {
            let id = self.next_request_id();
            let request = Request::new(
                id,
                protocol::METHOD_RESOURCES_UNSUBSCRIBE,
                Some(json!({ "uri": uri })),
            );
            self.submit(session, request, Origin::Internal);
        }
    }

    /// `notifications/resources/updated`: only for URIs subscribed on this
    /// session, and only to the connections that subscribed (ADR-0007 d17).
    pub(super) fn resource_updated(&mut self, session: SessionId, n: Notification) {
        let uri = n
            .params
            .as_ref()
            .and_then(|p| p.get("uri"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let conns = uri
            .as_ref()
            .and_then(|u| self.subscriptions.get(&(session, u.clone())))
            .cloned();
        let (Some(uri), Some(conns)) = (uri, conns) else {
            self.audit(
                AuditEvent::NotificationDropped,
                json!({ "session": session.to_string(), "method": n.method, "reason": "not subscribed on this session" }),
            );
            return;
        };
        let Some(server) = self
            .sessions
            .get(&session)
            .map(|s| s.target.server().to_string())
        else {
            return;
        };
        let mut params = n.params.unwrap_or_else(|| json!({}));
        params["uri"] = json!(kbi_names::uri::to_wire(
            &self.settings.resource_scheme,
            &server,
            &uri
        ));
        for conn in conns {
            if self.agents.contains_key(&conn) {
                let p = params.clone();
                self.notify(
                    Dest::Agent(conn),
                    protocol::NOTIF_RESOURCES_UPDATED,
                    Some(p),
                );
            }
        }
    }

    // ── prompts ─────────────────────────────────────────────────────────────

    /// Resolve and check a prompt wire name for `conn`. Errors go to the
    /// agent.
    fn prompt_route(
        &mut self,
        conn: ConnId,
        id: &RequestId,
        wire: Option<String>,
    ) -> Option<Route> {
        let dest = Dest::Agent(conn);
        let Some(wire) = wire else {
            let error = RpcError::invalid_params("missing prompt name");
            self.respond_error(dest, Some(id.clone()), error);
            return None;
        };
        let Some(route) = self.resolve(ListKind::Prompts, &wire) else {
            self.respond_error(dest, Some(id.clone()), unknown_prompt(&wire));
            return None;
        };
        if let Err(error) = self.check_access(conn, ListKind::Prompts, &wire, &route) {
            self.respond_error(dest, Some(id.clone()), error);
            return None;
        }
        Some(route)
    }

    pub(super) fn route_prompt_get(&mut self, conn: ConnId, req: Request) {
        let Some(route) = self.prompt_route(conn, &req.id, param_str(&req, "name")) else {
            return;
        };
        let Some(session) = self.session_or_respond(conn, &req.id, &route.server) else {
            return;
        };
        let mut params = req.params.unwrap_or_else(|| json!({}));
        params["name"] = json!(route.original);
        self.forward(conn, req.id, session, protocol::METHOD_PROMPTS_GET, params);
    }

    // ── completion ──────────────────────────────────────────────────────────

    /// `completion/complete`: the reference is reversed (ADR-0013 d16);
    /// arguments and context pass through.
    pub(super) fn route_completion(&mut self, conn: ConnId, req: Request) {
        let reference = req
            .params
            .as_ref()
            .and_then(|p| p.get("ref"))
            .cloned()
            .unwrap_or(Value::Null);
        let field = |f: &str| reference.get(f).and_then(Value::as_str).map(str::to_string);
        let (route, field_name) = match reference.get("type").and_then(Value::as_str) {
            Some("ref/prompt") => (self.prompt_route(conn, &req.id, field("name")), "name"),
            Some("ref/resource") => (self.resource_route(conn, &req.id, field("uri")), "uri"),
            _ => {
                let error = RpcError::invalid_params("ref must be ref/prompt or ref/resource");
                return self.respond_error(Dest::Agent(conn), Some(req.id), error);
            }
        };
        let Some(route) = route else {
            return;
        };
        let Some(session) = self.session_or_respond(conn, &req.id, &route.server) else {
            return;
        };
        let mut params = req.params.unwrap_or_else(|| json!({}));
        params["ref"][field_name] = json!(route.original);
        self.forward(
            conn,
            req.id,
            session,
            protocol::METHOD_COMPLETION_COMPLETE,
            params,
        );
    }
}
