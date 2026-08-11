use std::fmt;
use std::time::Instant;

use serde_json::Value;

/// Connection state of a backend server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerState {
    Connected,
    Disconnected,
    Failed(String),
}

impl fmt::Display for ServerState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ServerState::Connected => write!(f, "connected"),
            ServerState::Disconnected => write!(f, "disconnected"),
            ServerState::Failed(msg) => write!(f, "failed: {msg}"),
        }
    }
}

/// Per-server session state tracked by the kernel.
///
/// Holds metadata from the MCP handshake (server info, capabilities) and
/// runtime health information. Does NOT own the socket connection — the
/// `FramedWriter` lives in `Kernel::server_writers` and the `FramedReader`
/// runs in a spawned task.
pub struct ServerSession {
    /// Server name (e.g., "policy", "registry", "postgres").
    pub name: String,
    /// Socket path used to connect.
    pub socket_path: String,
    /// `serverInfo` from the MCP initialize response.
    pub server_info: Value,
    /// `capabilities` from the MCP initialize response.
    pub capabilities: Value,
    /// Number of tools registered from this server.
    pub tool_count: usize,
    /// Current connection state.
    pub state: ServerState,
    /// When the connection was established.
    pub connected_at: Option<Instant>,
    /// Whether this is a system server (started at boot) vs user-installed.
    pub is_system: bool,
}

impl ServerSession {
    pub fn new(
        name: String,
        socket_path: String,
        server_info: Value,
        capabilities: Value,
        tool_count: usize,
        is_system: bool,
    ) -> Self {
        Self {
            name,
            socket_path,
            server_info,
            capabilities,
            tool_count,
            state: ServerState::Connected,
            connected_at: Some(Instant::now()),
            is_system,
        }
    }

    pub fn mark_disconnected(&mut self) {
        self.state = ServerState::Disconnected;
    }

    pub fn mark_failed(&mut self, error: String) {
        self.state = ServerState::Failed(error);
    }

    pub fn is_healthy(&self) -> bool {
        self.state == ServerState::Connected
    }
}

impl fmt::Display for ServerSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ({}, {} tools, {})",
            self.name,
            if self.is_system { "system" } else { "user" },
            self.tool_count,
            self.state,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_session() -> ServerSession {
        ServerSession::new(
            "test-server".into(),
            "/tmp/test.sock".into(),
            serde_json::json!({"name": "test", "version": "1.0"}),
            serde_json::json!({"tools": {}}),
            5,
            true,
        )
    }

    #[test]
    fn new_session_is_connected() {
        let s = make_session();
        assert_eq!(s.state, ServerState::Connected);
        assert!(s.is_healthy());
        assert!(s.connected_at.is_some());
    }

    #[test]
    fn mark_disconnected() {
        let mut s = make_session();
        s.mark_disconnected();
        assert_eq!(s.state, ServerState::Disconnected);
        assert!(!s.is_healthy());
    }

    #[test]
    fn mark_failed() {
        let mut s = make_session();
        s.mark_failed("connection reset".into());
        assert_eq!(s.state, ServerState::Failed("connection reset".into()));
        assert!(!s.is_healthy());
    }

    #[test]
    fn display_format() {
        let s = make_session();
        let display = format!("{s}");
        assert!(display.contains("test-server"));
        assert!(display.contains("system"));
        assert!(display.contains("5 tools"));
        assert!(display.contains("connected"));
    }
}
