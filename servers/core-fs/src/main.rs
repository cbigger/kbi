//! `kbi-core-fs`: started by `kbi-core-fs@<user>.service` as the agent's own
//! account, with the listening socket passed as `mcp`. Exits when its last
//! session closes; systemd starts it again on the next connection
//! (ADR-0007 d6).

use std::process::ExitCode;
use std::sync::Arc;

use kbi_server::{listen_fds, ServeOptions};

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let listener = match listen_fds::listener(listen_fds::MCP_FD_NAME) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("kbi-core-fs: {e}; it is started by kbi-core-fs@<user>.socket");
            return ExitCode::FAILURE;
        }
    };
    let handler = Arc::new(kbi_core_fs::CoreFs::from_env());
    match kbi_server::serve(listener, handler, ServeOptions::default()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kbi-core-fs: {e}");
            ExitCode::FAILURE
        }
    }
}
