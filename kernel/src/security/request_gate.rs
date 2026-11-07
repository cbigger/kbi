use crate::sessions::AgentSession;

/// Result of a per-request permission check.
#[derive(Debug)]
pub enum GateDecision {
    Allow,
    Deny { reason: String },
}

/// Check whether an agent is permitted to route a request to the given server.
///
/// Phase 4 checks server access only. Future phases add rate limiting,
/// call chain depth, and budget checks.
pub fn check_request(session: &AgentSession, target_server: &str) -> GateDecision {
    if session.may_access_server(target_server) {
        GateDecision::Allow
    } else {
        GateDecision::Deny {
            reason: format!(
                "agent {} (uid {}) is not permitted to access server '{}'",
                session.username.as_deref().unwrap_or("?"),
                session.uid,
                target_server,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::peercred::PeerCredentials;
    use std::collections::HashSet;

    #[test]
    fn allow_permitted_server() {
        let creds = PeerCredentials {
            uid: 1000,
            gid: 1000,
            pid: 1,
        };
        let permitted: HashSet<String> = ["postgres"].iter().map(|s| s.to_string()).collect();
        let session = AgentSession::new(1, creds, Some("agent-test".into()), permitted);

        assert!(matches!(
            check_request(&session, "postgres"),
            GateDecision::Allow
        ));
    }

    #[test]
    fn deny_unpermitted_server() {
        let creds = PeerCredentials {
            uid: 1000,
            gid: 1000,
            pid: 1,
        };
        let session = AgentSession::new(1, creds, None, HashSet::new());

        assert!(matches!(
            check_request(&session, "postgres"),
            GateDecision::Deny { .. }
        ));
    }
}
