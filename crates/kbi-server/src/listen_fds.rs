//! The sd_listen_fds protocol: `LISTEN_PID`, `LISTEN_FDS`, `LISTEN_FDNAMES`.
//!
//! Descriptors passed by systemd start at 3. The variables are removed after
//! reading, so child processes (for example the shim's stdio children) do not
//! inherit them, and the descriptors are marked close-on-exec.

use std::io;
use std::os::fd::{FromRawFd, RawFd};

/// First descriptor passed by systemd.
pub const SD_LISTEN_FDS_START: RawFd = 3;

/// Name of the descriptor carrying a server's MCP listening socket.
pub const MCP_FD_NAME: &str = "mcp";

/// Descriptors described by the environment, as (fd, name) pairs.
///
/// Pure function of the variable values, for testing. Returns an empty list
/// when the variables are absent or addressed to another process.
pub fn parse(
    listen_pid: Option<&str>,
    listen_fds: Option<&str>,
    listen_fdnames: Option<&str>,
    own_pid: u32,
) -> Vec<(RawFd, String)> {
    let Some(pid) = listen_pid.and_then(|p| p.parse::<u32>().ok()) else {
        return Vec::new();
    };
    if pid != own_pid {
        return Vec::new();
    }
    let Some(count) = listen_fds.and_then(|n| n.parse::<RawFd>().ok()) else {
        return Vec::new();
    };
    let names: Vec<&str> = listen_fdnames
        .map(|n| n.split(':').collect())
        .unwrap_or_default();
    (0..count.max(0))
        .map(|i| {
            let name = names.get(i as usize).copied().unwrap_or("unknown");
            (SD_LISTEN_FDS_START + i, name.to_string())
        })
        .collect()
}

/// Take the descriptors systemd passed to this process, removing the
/// environment variables and setting close-on-exec on each descriptor.
pub fn take_from_env() -> Vec<(RawFd, String)> {
    let pid = std::env::var("LISTEN_PID").ok();
    let fds = std::env::var("LISTEN_FDS").ok();
    let names = std::env::var("LISTEN_FDNAMES").ok();
    let result = parse(
        pid.as_deref(),
        fds.as_deref(),
        names.as_deref(),
        std::process::id(),
    );
    // Called once at startup, before other threads read the environment.
    std::env::remove_var("LISTEN_PID");
    std::env::remove_var("LISTEN_FDS");
    std::env::remove_var("LISTEN_FDNAMES");
    for (fd, _) in &result {
        // SAFETY: fcntl on a descriptor systemd passed to us; failure is ignored.
        unsafe {
            let flags = libc::fcntl(*fd, libc::F_GETFD);
            if flags >= 0 {
                libc::fcntl(*fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }
    }
    result
}

/// The listening socket named `name` (normally [`MCP_FD_NAME`]) as a tokio
/// listener. Fails if systemd did not pass such a descriptor.
pub fn listener(name: &str) -> io::Result<tokio::net::UnixListener> {
    let fds = take_from_env();
    let Some((fd, _)) = fds.iter().find(|(_, n)| n == name) else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no listening descriptor named {name:?} was passed by systemd"),
        ));
    };
    // SAFETY: systemd passed us ownership of this descriptor, and it is taken once.
    let std_listener = unsafe { std::os::unix::net::UnixListener::from_raw_fd(*fd) };
    std_listener.set_nonblocking(true)?;
    tokio::net::UnixListener::from_std(std_listener)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_named_descriptors() {
        let fds = parse(Some("42"), Some("2"), Some("mcp:control"), 42);
        assert_eq!(
            fds,
            vec![(3, "mcp".to_string()), (4, "control".to_string())]
        );
    }

    #[test]
    fn ignores_other_processes() {
        assert!(parse(Some("41"), Some("1"), Some("mcp"), 42).is_empty());
    }

    #[test]
    fn missing_or_malformed_variables() {
        assert!(parse(None, Some("1"), Some("mcp"), 42).is_empty());
        assert!(parse(Some("42"), None, Some("mcp"), 42).is_empty());
        assert!(parse(Some("x"), Some("1"), None, 42).is_empty());
        assert!(parse(Some("42"), Some("-1"), None, 42).is_empty());
    }

    #[test]
    fn unnamed_descriptors() {
        assert_eq!(
            parse(Some("42"), Some("1"), None, 42),
            vec![(3, "unknown".to_string())]
        );
    }
}
