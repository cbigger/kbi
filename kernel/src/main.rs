//! `kbi-kernel`: started by systemd from `kbi-kernel.service`, with
//! `kernel.sock` (`agents`) and `kernel-control.sock` (`control`) passed as
//! named descriptors.

use std::path::Path;

use anyhow::{Context, Result};
use tracing::{info, warn};

use kbi_kernel::config::{self, KernelConfig};
use kbi_kernel::driver::{self, DriverConfig};
use kbi_kernel::systemd::{journal, notify};

/// The descriptor name of kernel.sock in `kbi-kernel.socket`.
const AGENTS_FD: &str = "agents";

#[tokio::main]
async fn main() -> Result<()> {
    let (config, warnings) = KernelConfig::load(Path::new(config::DEFAULT_PATH))?;
    journal::init_logging(&config.kernel.log_level);
    for w in warnings {
        warn!("kernel.toml: {w}");
    }

    let listener = kbi_server::listen_fds::listener(AGENTS_FD)
        .context("kernel.sock must be passed by kbi-kernel.socket")?;
    // The control socket (kernel-control.sock) is served from Phase 3.

    let driver_config = DriverConfig::installed(&config);
    notify::notify_ready();
    let _watchdog = notify::spawn_watchdog_task();
    info!(version = env!("CARGO_PKG_VERSION"), "kernel ready");

    driver::run(listener, driver_config, shutdown_signal()).await?;
    Ok(())
}

async fn shutdown_signal() {
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}
