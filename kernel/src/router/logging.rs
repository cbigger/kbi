//! MCP logging (Phase 2 plan section 3; ADR-0007 d17).
//!
//! - `logging/setLevel` from an agent connection sets that connection's
//!   level. Sessions are shared by an account's connections, so each of the
//!   account's sessions is sent the most verbose level any of its
//!   connections asked for, if its server offers `logging`.
//! - A server's `notifications/message` always goes to the journal, and to
//!   those of the session's account's connections whose own level admits
//!   it. A connection that never set a level receives none.

use serde_json::{json, Value};

use super::session::{Origin, SessionState};
use super::{AuditEvent, ConnId, Dest, Output, Router, SessionId, SessionOwner};
use crate::jsonrpc::types::{Notification, Request, RpcError};
use crate::mcp::protocol;

/// RFC 5424 severities, as MCP names them, from most to least verbose.
const LEVELS: [&str; 8] = [
    "debug",
    "info",
    "notice",
    "warning",
    "error",
    "critical",
    "alert",
    "emergency",
];

/// A log level; lower is more verbose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct LogLevel(u8);

impl LogLevel {
    pub fn parse(name: &str) -> Option<LogLevel> {
        LEVELS
            .iter()
            .position(|l| *l == name)
            .map(|i| LogLevel(i as u8))
    }

    pub fn name(self) -> &'static str {
        LEVELS[self.0 as usize]
    }
}

impl Router {
    /// `logging/setLevel` from an agent connection.
    pub(super) fn set_log_level(&mut self, conn: ConnId, req: Request) {
        let level = req
            .params
            .as_ref()
            .and_then(|p| p.get("level"))
            .and_then(Value::as_str)
            .and_then(LogLevel::parse);
        let Some(level) = level else {
            let error =
                RpcError::invalid_params(format!("level must be one of {}", LEVELS.join(", ")));
            return self.respond_error(Dest::Agent(conn), Some(req.id), error);
        };
        let Some(agent) = self.agents.get_mut(&conn) else {
            return;
        };
        agent.log_level = Some(level);
        let uid = agent.peer.uid;
        self.respond(Dest::Agent(conn), req.id, json!({}));
        self.sync_account_log_level(uid);
    }

    /// The most verbose level any of `uid`'s connections asked for.
    fn account_log_level(&self, uid: u32) -> Option<LogLevel> {
        self.agents
            .values()
            .filter(|a| a.peer.uid == uid)
            .filter_map(|a| a.log_level)
            .min()
    }

    /// Bring every ready session of `uid` to the account's level.
    pub(super) fn sync_account_log_level(&mut self, uid: u32) {
        let sessions: Vec<SessionId> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.owner == SessionOwner::Agent(uid))
            .map(|(id, _)| *id)
            .collect();
        for session in sessions {
            self.sync_session_log_level(session);
        }
    }

    /// Send a ready session the account's level, if its server offers
    /// logging and has not been sent that level already.
    pub(super) fn sync_session_log_level(&mut self, session: SessionId) {
        let Some(s) = self.sessions.get(&session) else {
            return;
        };
        let SessionOwner::Agent(uid) = s.owner else {
            return;
        };
        let offers = s.capabilities.get("logging").is_some();
        if s.state != SessionState::Ready || !offers {
            return;
        }
        let Some(level) = self.account_log_level(uid) else {
            return;
        };
        if s.log_level == Some(level) {
            return;
        }
        if let Some(s) = self.sessions.get_mut(&session) {
            s.log_level = Some(level);
        }
        let id = self.next_request_id();
        let request = Request::new(
            id,
            protocol::METHOD_LOGGING_SET_LEVEL,
            Some(json!({ "level": level.name() })),
        );
        self.submit(session, request, Origin::Internal);
    }

    /// `notifications/message` from a server.
    pub(super) fn server_log(&mut self, session: SessionId, n: Notification) {
        let Some(s) = self.sessions.get(&session) else {
            return;
        };
        let server = s.target.server().to_string();
        let owner = s.owner.clone();
        let params = n.params.clone().unwrap_or(Value::Null);
        let level = params
            .get("level")
            .and_then(Value::as_str)
            .and_then(LogLevel::parse);
        let Some(level) = level else {
            self.audit(
                AuditEvent::NotificationDropped,
                json!({ "session": session.to_string(), "method": n.method, "reason": "no valid level" }),
            );
            return;
        };
        self.out.push(Output::ServerLog {
            server,
            session,
            level: level.name().to_string(),
            logger: params
                .get("logger")
                .and_then(Value::as_str)
                .map(str::to_string),
            data: params.get("data").cloned().unwrap_or(Value::Null),
        });
        let SessionOwner::Agent(uid) = owner else {
            return;
        };
        let to: Vec<ConnId> = self
            .agents
            .iter()
            .filter(|(_, a)| a.peer.uid == uid && a.log_level.is_some_and(|l| level >= l))
            .map(|(c, _)| *c)
            .collect();
        for conn in to {
            self.notify(
                Dest::Agent(conn),
                protocol::NOTIF_LOGGING_MESSAGE,
                Some(params.clone()),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_order_from_verbose_to_severe() {
        let debug = LogLevel::parse("debug").unwrap();
        let error = LogLevel::parse("error").unwrap();
        assert!(debug < error);
        assert_eq!(LogLevel::parse("emergency").unwrap().name(), "emergency");
        assert!(LogLevel::parse("verbose").is_none());
        assert!(LogLevel::parse("ERROR").is_none());
    }
}
