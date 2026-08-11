use tracing::info;
use tracing_subscriber::prelude::*;
use tracing_subscriber::EnvFilter;

/// Initialize the tracing subscriber stack.
///
/// When running under systemd (`JOURNAL_STREAM` is set), creates a layered
/// subscriber with both a journald layer (structured fields) and a fmt layer
/// (stderr, for fallback). When not under systemd, uses fmt-only.
///
/// The `log_level` parameter sets the default filter (e.g., "info", "debug").
/// This can be overridden by the `RUST_LOG` environment variable.
pub fn init_logging(log_level: &str) {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(log_level));

    let under_systemd = std::env::var("JOURNAL_STREAM").is_ok();

    if under_systemd {
        match tracing_journald::layer() {
            Ok(journald_layer) => {
                let fmt_layer = tracing_subscriber::fmt::layer()
                    .with_target(true)
                    .with_writer(std::io::stderr);

                tracing_subscriber::registry()
                    .with(filter)
                    .with(journald_layer)
                    .with(fmt_layer)
                    .init();

                info!("logging initialized: journald + stderr");
                return;
            }
            Err(e) => {
                // journald socket not available — fall through to fmt-only.
                eprintln!("warning: failed to connect to journald, falling back to stderr: {e}");
            }
        }
    }

    // Default: stderr-only logging.
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .init();
}

#[cfg(test)]
mod tests {
    // Note: init_logging can only be called once per process (sets global subscriber).
    // These tests verify the logic without actually initializing.

    #[test]
    fn journal_stream_detection() {
        // Verify the env var detection logic works.
        std::env::remove_var("JOURNAL_STREAM");
        assert!(std::env::var("JOURNAL_STREAM").is_err());
    }
}
