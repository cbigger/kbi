//! Periodic re-resolution of agents' permissions (ADR-0009 d12; Phase 3
//! plan section 1).
//!
//! Changes root makes with ordinary Linux tools produce no notification, so
//! every `policy_cache_ttl_secs` the kernel looks up each connected account
//! again. An account is one agent, however many connections it has
//! (ADR-0014 d6), so it is looked up once and every connection shares the
//! result. Phase 4's control socket and `kbi agent refresh` ask for one
//! account at once through the same path.

use std::collections::BTreeSet;

use serde_json::json;

use super::agent::AgentState;
use super::errors::{permission_denied, unavailable};
use super::requests::order_key;
use super::{
    AuditEvent, CloseReason, ConnId, Dest, Output, Permissions, Router, SessionId, SessionOwner,
    SessionTarget, TimerId,
};
use crate::jsonrpc::types::RequestId;
use crate::mcp::protocol;

impl Router {
    /// Accounts with resolved permissions.
    fn connected_accounts(&self) -> BTreeSet<u32> {
        self.agents
            .values()
            .filter(|a| a.state != AgentState::Resolving)
            .map(|a| a.peer.uid)
            .collect()
    }

    /// Start the refresh timer if it is not running.
    pub(super) fn arm_refresh(&mut self) {
        if self.refresh_armed {
            return;
        }
        self.refresh_armed = true;
        self.out.push(Output::StartTimer {
            timer: TimerId::PermissionRefresh,
            after: self.settings.permission_refresh,
        });
    }

    /// The refresh timer fired: look up every connected account once, and
    /// keep the timer running while any remain.
    pub(super) fn refresh_due(&mut self) {
        self.refresh_armed = false;
        let accounts = self.connected_accounts();
        if accounts.is_empty() {
            return;
        }
        for uid in accounts {
            self.request_refresh(uid);
        }
        self.arm_refresh();
    }

    /// Ask the driver to resolve `uid` again, unless a lookup is running.
    pub(super) fn request_refresh(&mut self, uid: u32) {
        if self.refreshing.insert(uid) {
            self.out.push(Output::RefreshPermissions { uid });
        }
    }

    /// A refresh finished. A failed lookup keeps the account's current
    /// permissions until the next cycle (Phase 3 plan, design call 3).
    pub(super) fn permissions_refreshed(&mut self, uid: u32, result: Result<Permissions, String>) {
        self.refreshing.remove(&uid);
        let new = match result {
            Ok(new) => new,
            Err(reason) => {
                self.audit(
                    AuditEvent::PermissionsLookupFailed,
                    json!({ "uid": uid, "reason": reason, "kept": "current permissions" }),
                );
                return;
            }
        };
        let old = self
            .agents
            .values()
            .find(|a| a.peer.uid == uid && a.state != AgentState::Resolving)
            .and_then(|a| a.permissions.clone());
        // An account that had a passwd entry and has none now was removed
        // (Phase 3 plan, design call 6).
        if let Some(name) = old.as_ref().and_then(|o| o.username.clone()) {
            if new.username.is_none() {
                return self.remove_account(uid, &name);
            }
        }
        for agent in self.agents.values_mut() {
            if agent.peer.uid == uid && agent.state != AgentState::Resolving {
                agent.permissions = Some(new.clone());
            }
        }
        if let Some(old) = old.filter(|old| *old != new) {
            self.apply_change(uid, &old, &new);
        }
    }

    /// An account's permissions changed: act on what it lost, and tell its
    /// connections (ADR-0009 d12).
    fn apply_change(&mut self, uid: u32, old: &Permissions, new: &Permissions) {
        let gained: Vec<&String> = new.servers.difference(&old.servers).collect();
        let lost: Vec<&String> = old.servers.difference(&new.servers).collect();
        self.audit(
            AuditEvent::PermissionsChanged,
            json!({
                "uid": uid,
                "gained": gained,
                "lost": lost,
                "exec": { "from": old.has_exec(), "to": new.has_exec() },
                "username": { "from": old.username, "to": new.username },
            }),
        );

        let owned: Vec<(SessionId, SessionTarget)> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.owner == SessionOwner::Agent(uid))
            .map(|(id, s)| (*id, s.target.clone()))
            .collect();
        for (session, target) in owned {
            let server = target.server().to_string();
            if !new.permits(&server) {
                // Revocation, not an outage (Phase 3 plan, design call 5).
                let error = permission_denied(&format!("access to server {server} was revoked"));
                self.end_session(session, "access revoked", error);
            } else if let SessionTarget::PerAgent { user, .. } = &target {
                // Per-agent sockets are named by user (ADR-0011 d1).
                if new.username.as_deref() != Some(user.as_str()) {
                    let error = unavailable(&server, "the account was renamed");
                    self.end_session(session, "account renamed", error);
                }
            }
        }

        if old.has_exec() && !new.has_exec() {
            self.cancel_gated_calls(uid);
        }

        let conns: Vec<ConnId> = self
            .agents
            .iter()
            .filter(|(_, a)| a.peer.uid == uid && a.state == AgentState::Ready)
            .map(|(c, _)| *c)
            .collect();
        for conn in conns {
            for method in [
                protocol::NOTIF_TOOLS_LIST_CHANGED,
                protocol::NOTIF_PROMPTS_LIST_CHANGED,
                protocol::NOTIF_RESOURCES_LIST_CHANGED,
            ] {
                self.notify(Dest::Agent(conn), method, None);
            }
        }
    }

    /// The account was removed: close all its connections and sessions
    /// (ADR-0009 d12).
    fn remove_account(&mut self, uid: u32, username: &str) {
        let conns: Vec<ConnId> = self
            .agents
            .iter()
            .filter(|(_, a)| a.peer.uid == uid)
            .map(|(c, _)| *c)
            .collect();
        self.audit(
            AuditEvent::AgentRemoved,
            json!({ "uid": uid, "username": username, "connections": conns.len() }),
        );
        for conn in conns {
            self.agent_closed(conn, CloseReason::Requested);
            self.out.push(Output::CloseAgent { conn });
        }
        let sessions: Vec<(SessionId, String)> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.owner == SessionOwner::Agent(uid))
            .map(|(id, s)| (*id, s.target.server().to_string()))
            .collect();
        for (session, server) in sessions {
            let error = unavailable(&server, "the account was removed");
            self.end_session(session, "account removed", error);
        }
    }

    /// Exec was revoked: cancel the account's exec-gated calls. Core-fs is
    /// sent `notifications/cancelled`; from Phase 5 it terminates the
    /// command (Phase 3 plan, design call 4).
    fn cancel_gated_calls(&mut self, uid: u32) {
        let mut gated: Vec<(RequestId, ConnId, RequestId)> = self
            .in_flight
            .iter()
            .filter(|(_, e)| e.exec_gated && !e.cancelled)
            .filter_map(|(id, e)| {
                let (conn, original) = e.origin.agent()?;
                let mine = self.agents.get(&conn).is_some_and(|a| a.peer.uid == uid);
                mine.then(|| (id.clone(), conn, original.clone()))
            })
            .collect();
        gated.sort_by_key(|(id, _, _)| order_key(id));
        for (kernel_id, conn, original_id) in gated {
            self.cancel_in_flight(&kernel_id, json!("exec was revoked"));
            let error = permission_denied("exec was revoked");
            self.respond_error(Dest::Agent(conn), Some(original_id), error);
        }
    }
}
