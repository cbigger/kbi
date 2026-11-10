//! Session lifecycle: idle release, the session cap and reconnect backoff
//! (ADR-0007 d5 to d7).
//!
//! - **Idle release.** A ready session with nothing in flight and no
//!   subscriptions is released after `idle_timeout`. A server exits when its
//!   last connection closes, and systemd reactivates it on the next need.
//! - **Session cap.** A shared server has at most its cap of sessions. A new
//!   session evicts the least recently used idle one, or waits for a slot
//!   until the connect timeout. Per-agent servers run one instance per
//!   account and are not capped.
//! - **Backoff.** A target that failed to connect or initialize cools down
//!   before the next attempt, doubling up to a maximum; requests meanwhile
//!   fail at once with the last reason.

use std::time::Duration;

use serde_json::json;

use super::errors::unavailable;
use super::session::SessionState;
use super::{AuditEvent, Output, Router, SessionId, SessionOwner, SessionTarget, TimerId};
use crate::jsonrpc::types::RpcError;

/// A target's reconnect cool-down.
#[derive(Debug, Clone)]
pub(super) struct Backoff {
    /// The current cool-down; doubled on the next failure.
    pub delay: Duration,
    /// Attempts are held off until the backoff timer fires.
    pub cooling: bool,
    pub reason: String,
}

fn shared(target: &SessionTarget) -> bool {
    !matches!(target, SessionTarget::PerAgent { .. })
}

fn human(d: Duration) -> String {
    if d.as_millis() < 1000 {
        format!("{} ms", d.as_millis())
    } else {
        format!("{} s", d.as_secs())
    }
}

impl Router {
    /// The session cap of a shared server: its approval's value, or the ring
    /// default.
    pub(super) fn session_cap(&self, server: &str) -> usize {
        let entry = self.catalog.servers.get(server);
        let ring_default = match entry.map(|e| e.ring) {
            Some(2) => self.settings.max_sessions_ring2,
            _ => self.settings.max_sessions,
        };
        entry
            .and_then(|e| e.max_sessions)
            .unwrap_or(ring_default)
            .max(1) as usize
    }

    /// Sessions holding a slot of shared `server`.
    fn slots_used(&self, server: &str) -> usize {
        self.sessions
            .values()
            .filter(|s| {
                shared(&s.target)
                    && s.target.server() == server
                    && s.state != SessionState::WaitingForSlot
            })
            .count()
    }

    pub(super) fn at_cap(&self, target: &SessionTarget) -> bool {
        shared(target) && self.slots_used(target.server()) >= self.session_cap(target.server())
    }

    /// Ready, with nothing queued or in flight (cancelled requests excepted:
    /// a server owes no reply to them) and no subscriptions.
    pub(super) fn is_idle(&self, session: SessionId) -> bool {
        let Some(s) = self.sessions.get(&session) else {
            return false;
        };
        s.state == SessionState::Ready
            && s.queued.is_empty()
            && !self
                .in_flight
                .values()
                .any(|e| e.session == session && !e.cancelled)
            && !self.subscriptions.keys().any(|(sid, _)| *sid == session)
    }

    /// The least recently used idle session of shared `server`.
    pub(super) fn lru_idle(&self, server: &str) -> Option<SessionId> {
        self.sessions
            .iter()
            .filter(|(id, s)| {
                shared(&s.target) && s.target.server() == server && self.is_idle(**id)
            })
            .min_by_key(|(_, s)| s.last_used)
            .map(|(id, _)| *id)
    }

    /// The session is being used: it is no longer idle, and it moves to the
    /// back of the eviction order.
    pub(super) fn touch(&mut self, session: SessionId) {
        self.use_clock += 1;
        if let Some(s) = self.sessions.get_mut(&session) {
            s.last_used = self.use_clock;
            s.generation += 1;
            s.idle_armed = false;
        }
    }

    /// If the session has become idle: hand its slot to a session waiting
    /// for one, or start its idle timer.
    pub(super) fn check_idle(&mut self, session: SessionId) {
        if !self.is_idle(session) {
            return;
        }
        let s = &self.sessions[&session];
        if s.idle_armed {
            return;
        }
        let server = s.target.server().to_string();
        let someone_waiting = shared(&s.target)
            && self
                .sessions
                .values()
                .any(|w| w.state == SessionState::WaitingForSlot && w.target.server() == server);
        if someone_waiting {
            self.release_session(session, "released for a session waiting for a slot");
            return;
        }
        let generation = s.generation;
        if let Some(s) = self.sessions.get_mut(&session) {
            s.idle_armed = true;
        }
        self.out.push(Output::StartTimer {
            timer: TimerId::Idle {
                session,
                generation,
            },
            after: self.settings.idle_timeout,
        });
    }

    pub(super) fn idle_timer(&mut self, session: SessionId, generation: u64) {
        let current = self.sessions.get(&session).map(|s| s.generation);
        if current == Some(generation) && self.is_idle(session) {
            self.release_session(session, "idle");
        }
    }

    /// Close a session that has not failed: idle, or evicted for the cap.
    /// Only cancelled requests can remain on it; they are forgotten.
    pub(super) fn release_session(&mut self, session: SessionId, reason: &str) {
        let Some(server) = self
            .sessions
            .get(&session)
            .map(|s| s.target.server().to_string())
        else {
            return;
        };
        self.end_session(session, reason, unavailable(&server, reason));
    }

    /// Close a session on the kernel's decision, failing anything still in
    /// flight on it with `error`.
    pub(super) fn end_session(&mut self, session: SessionId, reason: &str, error: RpcError) {
        let Some(s) = self.sessions.remove(&session) else {
            return;
        };
        self.session_index
            .remove(&(s.owner.clone(), s.target.clone()));
        let server = s.target.server().to_string();
        self.audit(
            AuditEvent::SessionClosed,
            json!({ "session": session.to_string(), "server": server, "reason": reason }),
        );
        self.subscriptions.retain(|(sid, _), _| *sid != session);
        self.fail_session_requests_with(session, reason, error);
        self.out.push(Output::CloseSession { session });
        self.promote_waiting(&s.target);
    }

    /// A slot of `target`'s server may have freed: start connecting the
    /// session that has waited longest.
    pub(super) fn promote_waiting(&mut self, target: &SessionTarget) {
        if !shared(target) || self.at_cap(target) {
            return;
        }
        let server = target.server();
        let next = self
            .sessions
            .iter()
            .filter(|(_, s)| s.state == SessionState::WaitingForSlot && s.target.server() == server)
            .map(|(id, _)| *id)
            .next();
        if let Some(id) = next {
            let s = self.sessions.get_mut(&id).expect("found above");
            s.state = SessionState::Connecting;
            let target = s.target.clone();
            self.out.push(Output::OpenSession {
                session: id,
                target,
            });
        }
    }

    // ── backoff ─────────────────────────────────────────────────────────────

    /// Requests for a cooling target fail at once with the last reason.
    pub(super) fn cooling(&self, owner: &SessionOwner, target: &SessionTarget) -> Option<String> {
        let b = self.backoff.get(&(owner.clone(), target.clone()))?;
        b.cooling.then(|| {
            format!(
                "{}; the next attempt is allowed {} after that failure",
                b.reason,
                human(b.delay)
            )
        })
    }

    /// A target failed to connect or initialize: cool it down.
    pub(super) fn record_failure(
        &mut self,
        owner: SessionOwner,
        target: SessionTarget,
        reason: &str,
    ) {
        let key = (owner.clone(), target.clone());
        let delay = match self.backoff.get(&key) {
            Some(b) => (b.delay * 2).min(self.settings.backoff_max),
            None => self.settings.backoff_initial,
        };
        self.backoff.insert(
            key,
            Backoff {
                delay,
                cooling: true,
                reason: reason.to_string(),
            },
        );
        self.out.push(Output::StartTimer {
            timer: TimerId::Backoff { owner, target },
            after: delay,
        });
    }

    pub(super) fn backoff_over(&mut self, owner: SessionOwner, target: SessionTarget) {
        if let Some(b) = self.backoff.get_mut(&(owner, target)) {
            b.cooling = false;
        }
    }
}
