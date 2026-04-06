use std::time::Duration;

use tracing::debug;

/// Notify systemd that the kernel is starting up (not yet ready).
///
/// Sends `READY=0` and `STATUS=Booting...` — corresponds to boot sequence step 4.
pub fn notify_booting() {
    let _ = sd_notify::notify(&[
        sd_notify::NotifyState::Status("Booting..."),
    ]);
    debug!("sd_notify: STATUS=Booting...");
}

/// Notify systemd that the kernel is ready to accept connections.
///
/// Sends `READY=1` — corresponds to boot sequence step 13.
pub fn notify_ready() {
    let _ = sd_notify::notify(&[
        sd_notify::NotifyState::Ready,
        sd_notify::NotifyState::Status("Running"),
    ]);
    debug!("sd_notify: READY=1");
}

/// Send a watchdog ping to systemd.
///
/// Must be called periodically when `WatchdogSec` is set in the service unit.
pub fn notify_watchdog() {
    let _ = sd_notify::notify(&[sd_notify::NotifyState::Watchdog]);
}

/// Update the status string visible in `systemctl status`.
pub fn notify_status(status: &str) {
    let _ = sd_notify::notify(&[sd_notify::NotifyState::Status(status)]);
}

/// Spawn a background task that sends watchdog pings at half the configured interval.
///
/// Reads `WATCHDOG_USEC` from the environment (set by systemd when `WatchdogSec` is
/// configured). Returns `None` if the variable is absent (not running under systemd
/// or no watchdog configured).
pub fn spawn_watchdog_task() -> Option<tokio::task::JoinHandle<()>> {
    let usec: u64 = std::env::var("WATCHDOG_USEC").ok()?.parse().ok()?;
    // Ping at half the timeout, as recommended by systemd documentation.
    let interval = Duration::from_micros(usec / 2);

    debug!(
        interval_ms = interval.as_millis(),
        "spawning watchdog task"
    );

    Some(tokio::spawn(async move {
        let mut ticker = tokio::time::interval(interval);
        loop {
            ticker.tick().await;
            notify_watchdog();
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notify_functions_do_not_panic_without_socket() {
        // NOTIFY_SOCKET is not set in test environment — all calls should no-op.
        notify_booting();
        notify_ready();
        notify_watchdog();
        notify_status("test status");
    }

    #[test]
    fn spawn_watchdog_returns_none_without_env() {
        // WATCHDOG_USEC is not set in test environment.
        std::env::remove_var("WATCHDOG_USEC");
        assert!(spawn_watchdog_task().is_none());
    }
}
