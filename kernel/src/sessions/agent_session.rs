use std::collections::HashSet;

use crate::security::peercred::PeerCredentials;

/// Per-agent session state, created at connection time after SO_PEERCRED extraction
/// and group-based permission resolution.
#[derive(Debug, Clone)]
pub struct AgentSession {
    /// Kernel-assigned agent ID.
    pub agent_id: u64,
    /// Unix uid from SO_PEERCRED.
    pub uid: u32,
    /// Unix primary gid from SO_PEERCRED.
    pub gid: u32,
    /// Process ID from SO_PEERCRED.
    pub pid: i32,
    /// Resolved Unix username (e.g., "agent-claude-work"). `None` if uid has no passwd entry.
    pub username: Option<String>,
    /// Set of server names this agent is permitted to access, derived from Unix group membership.
    pub permitted_servers: HashSet<String>,
    /// Whether the agent declared `capabilities.sampling` in its `initialize` request.
    /// When false, the kernel cannot forward `sampling/createMessage` requests to it.
    pub supports_sampling: bool,
    /// Whether the agent declared `capabilities.elicitation` in its `initialize` request.
    pub supports_elicitation: bool,
}

impl AgentSession {
    pub fn new(
        agent_id: u64,
        creds: PeerCredentials,
        username: Option<String>,
        permitted_servers: HashSet<String>,
    ) -> Self {
        Self {
            agent_id,
            uid: creds.uid,
            gid: creds.gid,
            pid: creds.pid,
            username,
            permitted_servers,
            supports_sampling: false,
            supports_elicitation: false,
        }
    }

    /// Builder-style helper to set the declared client capabilities.
    pub fn with_capabilities(
        mut self,
        supports_sampling: bool,
        supports_elicitation: bool,
    ) -> Self {
        self.supports_sampling = supports_sampling;
        self.supports_elicitation = supports_elicitation;
        self
    }

    /// Check if this agent has permission to access the given server.
    pub fn may_access_server(&self, server: &str) -> bool {
        self.permitted_servers.contains(server)
    }
}

impl std::fmt::Display for AgentSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "agent_id={} uid={} user={} servers={}",
            self.agent_id,
            self.uid,
            self.username.as_deref().unwrap_or("?"),
            self.permitted_servers.len(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn may_access_server() {
        let creds = PeerCredentials {
            uid: 1000,
            gid: 1000,
            pid: 42,
        };
        let permitted: HashSet<String> = ["postgres", "github"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let session = AgentSession::new(1, creds, Some("agent-test".into()), permitted);

        assert!(session.may_access_server("postgres"));
        assert!(session.may_access_server("github"));
        assert!(!session.may_access_server("slack"));
    }

    #[test]
    fn empty_permissions_denies_all() {
        let creds = PeerCredentials {
            uid: 1000,
            gid: 1000,
            pid: 42,
        };
        let session = AgentSession::new(1, creds, None, HashSet::new());

        assert!(!session.may_access_server("postgres"));
    }
}
