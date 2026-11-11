//! The `kbi` command: `kbi connect` (ADR-0014 d1 to d3), and the
//! administration commands as their phases add them.

pub mod connect;
pub mod server;

use std::future::Future;

/// Run the CLI's async work and return its result without waiting for
/// blocking threads.
///
/// `tokio::io::stdin()` reads on a blocking thread, and a runtime dropped
/// normally waits for that read to finish. A `kbi connect` whose kernel side
/// had closed would then keep running until its client closed stdin, which
/// clients that keep the server's pipes open never do. Shutting the runtime
/// down in the background lets the process exit; process exit ends the
/// thread (ADR-0014 d1: the bridge exits when either side closes).
pub fn run<F: Future>(work: F) -> F::Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a current-thread runtime builds");
    let output = runtime.block_on(work);
    runtime.shutdown_background();
    output
}
