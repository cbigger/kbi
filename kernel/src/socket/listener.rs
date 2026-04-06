use std::path::Path;

use anyhow::{Context, Result};
use tokio::net::UnixListener;
use tracing::info;

/// Bind and listen on the agent-facing Unix socket.
///
/// If the socket file already exists, it is removed first (handles unclean shutdown).
pub async fn bind_agent_listener(path: &str) -> Result<UnixListener> {
    let socket_path = Path::new(path);

    // Ensure parent directory exists.
    if let Some(parent) = socket_path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .with_context(|| format!("failed to create socket directory: {}", parent.display()))?;
    }

    // Remove stale socket file if present.
    if socket_path.exists() {
        tokio::fs::remove_file(socket_path)
            .await
            .with_context(|| format!("failed to remove stale socket: {}", socket_path.display()))?;
    }

    let listener = UnixListener::bind(socket_path)
        .with_context(|| format!("failed to bind agent listener: {}", socket_path.display()))?;

    info!(path = %socket_path.display(), "agent listener bound");
    Ok(listener)
}
