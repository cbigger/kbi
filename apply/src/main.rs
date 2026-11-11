//! `kbi-apply`: started by `kbi-apply.service`, with `apply-units.sock`
//! (`units`) and `apply-admin.sock` (`admin`) passed by systemd.

use std::os::unix::io::FromRawFd;
use std::process::ExitCode;

use kbi_server::listen_fds;

fn listener(fds: &[(i32, String)], name: &str) -> Option<tokio::net::UnixListener> {
    let (fd, _) = fds.iter().find(|(_, n)| n == name)?;
    // SAFETY: systemd passed us this descriptor, and it is taken once.
    let std_listener = unsafe { std::os::unix::net::UnixListener::from_raw_fd(*fd) };
    std_listener.set_nonblocking(true).ok()?;
    tokio::net::UnixListener::from_std(std_listener).ok()
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        // `--apply-records`, for kbi-apply-boot.service, arrives with
        // agent records (Phase 4b).
        eprintln!("kbi-apply: unsupported arguments {args:?}");
        return ExitCode::from(2);
    }
    let fds = listen_fds::take_from_env();
    let units = listener(&fds, "units");
    let admin = listener(&fds, "admin");
    if units.is_none() && admin.is_none() {
        eprintln!("kbi-apply: no sockets passed; it is started by kbi-apply-units.socket and kbi-apply-admin.socket");
        return ExitCode::FAILURE;
    }
    match kbi_apply::serve(units, admin, kbi_apply::ApplyConfig::installed()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kbi-apply: {e}");
            ExitCode::FAILURE
        }
    }
}
