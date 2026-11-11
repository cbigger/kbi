//! The bridge's process ends when its work does, even while its standard
//! input is still open: clients keep the server's pipes open, and a
//! `kbi connect` whose kernel side closed must exit anyway (ADR-0014 d1).
//! Kept in its own test binary, because it replaces file descriptor 0.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use tokio::io::AsyncReadExt;

#[test]
fn run_returns_while_stdin_is_still_open() {
    // Standard input becomes a pipe whose writer stays open.
    let mut fds = [0; 2];
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    let (read_end, write_end) = (fds[0], fds[1]);
    assert!(unsafe { libc::dup2(read_end, 0) } >= 0);

    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let start = Instant::now();
        kbi_cli::run(async {
            // As in relay(): a stdin read is pending when the other side ends.
            let mut stdin = tokio::io::stdin();
            let mut buf = [0u8; 16];
            let _ = tokio::time::timeout(Duration::from_millis(100), stdin.read(&mut buf)).await;
        });
        let _ = done.send(start.elapsed());
    });
    let elapsed = finished.recv_timeout(Duration::from_secs(3));
    // Let a stuck reader go, whatever happened.
    unsafe { libc::close(write_end) };
    let elapsed = elapsed.expect("run() must not wait for the blocked stdin read");
    assert!(elapsed < Duration::from_secs(2), "took {elapsed:?}");
}
