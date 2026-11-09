//! `kbi connect`: the stdio bridge between an MCP client and the kernel
//! (ADR-0014 d1 to d3; architecture.md section 9.4).
//!
//! It copies bytes between standard input and output and
//! `/run/kbi/kernel.sock` in both directions, without interpreting them, and
//! exits when either side closes. It runs as the client's account, so the
//! kernel identifies the agent by SO_PEERCRED. Only JSON-RPC goes to standard
//! output; diagnostics go to standard error.

use std::io;
use std::process::ExitCode;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::UnixStream;

/// Copy `from` to `to` until `from` ends, flushing after every read so a
/// message is never held back waiting for more input.
async fn pump<R, W>(mut from: R, mut to: W) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = from.read(&mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        to.write_all(&buf[..n]).await?;
        to.flush().await?;
    }
}

/// Relay between a client (`input`, `output`) and a kernel connection until
/// either side closes.
pub async fn relay<I, O>(kernel: UnixStream, input: I, output: O) -> io::Result<()>
where
    I: AsyncRead + Unpin,
    O: AsyncWrite + Unpin,
{
    let (from_kernel, mut to_kernel) = kernel.into_split();
    let up = async {
        let result = pump(input, &mut to_kernel).await;
        let _ = to_kernel.shutdown().await;
        result
    };
    let down = pump(from_kernel, output);
    tokio::select! {
        r = up => r,
        r = down => r,
    }
}

/// A peer going away is the normal way the bridge ends.
fn is_disconnect(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
    )
}

pub async fn run() -> ExitCode {
    let path = kbi_names::derived::KERNEL_SOCKET;
    let kernel = match UnixStream::connect(path).await {
        Ok(stream) => stream,
        Err(e) => {
            eprintln!("kbi connect: cannot connect to {path}: {e}");
            if e.kind() == io::ErrorKind::PermissionDenied {
                eprintln!(
                    "kbi connect: this account is not an agent (not in kbi-agents, and not root)"
                );
            }
            return ExitCode::FAILURE;
        }
    };
    match relay(kernel, tokio::io::stdin(), tokio::io::stdout()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if is_disconnect(&e) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kbi connect: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{duplex, AsyncBufReadExt, BufReader};
    use tokio::net::UnixListener;

    #[tokio::test]
    async fn copies_both_ways_and_ends_with_the_client() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k.sock");
        let listener = UnixListener::bind(&path).unwrap();
        // An echo "kernel".
        tokio::spawn(async move {
            let (s, _) = listener.accept().await.unwrap();
            let (r, mut w) = s.into_split();
            let mut lines = BufReader::new(r).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                w.write_all(format!("{line}\n").as_bytes()).await.unwrap();
            }
        });
        let (mut client_in, bridge_in) = duplex(64);
        let (bridge_out, client_out) = duplex(64);
        let bridge = tokio::spawn(relay(
            UnixStream::connect(&path).await.unwrap(),
            bridge_in,
            bridge_out,
        ));
        let mut replies = BufReader::new(client_out).lines();
        // A message split across writes arrives whole.
        client_in.write_all(b"{\"a\":").await.unwrap();
        client_in.write_all(b"1}\n").await.unwrap();
        assert_eq!(replies.next_line().await.unwrap().unwrap(), "{\"a\":1}");
        drop(client_in);
        bridge.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn ends_when_the_kernel_closes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k.sock");
        let listener = UnixListener::bind(&path).unwrap();
        tokio::spawn(async move {
            let (s, _) = listener.accept().await.unwrap();
            drop(s);
        });
        let (_client_in, bridge_in) = duplex(64);
        let (bridge_out, _client_out) = duplex(64);
        let result = relay(
            UnixStream::connect(&path).await.unwrap(),
            bridge_in,
            bridge_out,
        )
        .await;
        assert!(result.is_ok());
    }
}
