use std::os::unix::io::FromRawFd;
use std::path::Path;

use anyhow::{Context, Result};
use tokio::net::UnixListener;
use tracing::info;

/// Obtain the agent listener socket.
///
/// First checks for systemd socket activation (`LISTEN_FDS`).
/// Falls back to manual bind for development/testing.
pub async fn bind_agent_listener(path: &str) -> Result<UnixListener> {
    if let Some(listener) = try_socket_activation()? {
        info!("using systemd socket activation for agent listener");
        return Ok(listener);
    }

    // Manual bind (development mode).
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

    info!(path = %socket_path.display(), "agent listener bound (manual)");
    Ok(listener)
}

/// Check for systemd socket activation and return the inherited listener.
///
/// systemd passes pre-bound sockets starting at FD 3, with `LISTEN_PID` and
/// `LISTEN_FDS` environment variables. `LISTEN_FDNAMES` identifies them.
fn try_socket_activation() -> Result<Option<UnixListener>> {
    // Check LISTEN_PID matches our PID.
    let listen_pid = match std::env::var("LISTEN_PID") {
        Ok(val) => val,
        Err(_) => return Ok(None),
    };

    let our_pid = std::process::id().to_string();
    if listen_pid != our_pid {
        return Ok(None);
    }

    // Check LISTEN_FDS count.
    let listen_fds: u32 = std::env::var("LISTEN_FDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);

    if listen_fds == 0 {
        return Ok(None);
    }

    // FD 3 is the first (and for the kernel, only) socket.
    const SD_LISTEN_FDS_START: i32 = 3;
    let fd = SD_LISTEN_FDS_START;

    // Safety: we trust systemd to have passed a valid socket FD at position 3.
    // We set CLOEXEC to prevent leaking to child processes, and consume the
    // env vars so children don't misinterpret them.
    unsafe {
        // Set close-on-exec.
        let flags = libc::fcntl(fd, libc::F_GETFD);
        if flags >= 0 {
            libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
        }
    }

    // Convert to std UnixListener, set nonblocking for tokio.
    let std_listener = unsafe { std::os::unix::net::UnixListener::from_raw_fd(fd) };
    std_listener
        .set_nonblocking(true)
        .context("failed to set socket-activated FD to nonblocking")?;

    let listener = UnixListener::from_std(std_listener)
        .context("failed to convert socket-activated FD to tokio listener")?;

    // Clear env vars to prevent child processes from inheriting them.
    // Safety: we do this early in startup before spawning any tasks.
    std::env::remove_var("LISTEN_PID");
    std::env::remove_var("LISTEN_FDS");
    std::env::remove_var("LISTEN_FDNAMES");

    Ok(Some(listener))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_activation_returns_none_without_env() {
        std::env::remove_var("LISTEN_PID");
        std::env::remove_var("LISTEN_FDS");
        let result = try_socket_activation().unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn socket_activation_returns_none_for_wrong_pid() {
        std::env::set_var("LISTEN_PID", "999999999");
        std::env::set_var("LISTEN_FDS", "1");
        let result = try_socket_activation().unwrap();
        assert!(result.is_none());
        std::env::remove_var("LISTEN_PID");
        std::env::remove_var("LISTEN_FDS");
    }
}
