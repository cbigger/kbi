//! Accepting connections and running sessions.

use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncWrite, BufReader};
use tokio::net::UnixListener;
use tokio::task::JoinSet;
use tracing::{info, warn};

use crate::session::{self, Handler};
use crate::DEFAULT_MAX_MESSAGE_BYTES;

#[derive(Debug, Clone)]
pub struct ServeOptions {
    /// Largest accepted message, in bytes.
    pub max_message_bytes: usize,
    /// Return from [`serve`] when the last session closes, so the process can
    /// exit and systemd can reactivate it on the next connection (ADR-0007 d6).
    pub exit_when_idle: bool,
}

impl Default for ServeOptions {
    fn default() -> Self {
        ServeOptions {
            max_message_bytes: DEFAULT_MAX_MESSAGE_BYTES,
            exit_when_idle: true,
        }
    }
}

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

fn next_session_id() -> u64 {
    NEXT_SESSION.fetch_add(1, Ordering::Relaxed)
}

/// Accept connections on `listener` and run each as an independent session.
///
/// With `exit_when_idle`, returns once at least one session has run and none
/// remain.
pub async fn serve<H: Handler>(
    listener: UnixListener,
    handler: Arc<H>,
    opts: ServeOptions,
) -> io::Result<()> {
    let mut sessions = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let id = next_session_id();
                info!(session = id, "session opened");
                let (r, w) = stream.into_split();
                let h = handler.clone();
                let max = opts.max_message_bytes;
                sessions.spawn(async move {
                    session::run(h, BufReader::new(r), w, max, id).await;
                    id
                });
            }
            Some(done) = sessions.join_next(), if !sessions.is_empty() => {
                match done {
                    Ok(id) => info!(session = id, "session closed"),
                    Err(e) => warn!(error = %e, "session task failed"),
                }
                if opts.exit_when_idle && sessions.is_empty() {
                    return Ok(());
                }
            }
        }
    }
}

/// Run a single session over any byte stream.
pub async fn serve_connection<H, R, W>(reader: R, writer: W, handler: Arc<H>, opts: ServeOptions)
where
    H: Handler,
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send + 'static,
{
    session::run(
        handler,
        BufReader::new(reader),
        writer,
        opts.max_message_bytes,
        next_session_id(),
    )
    .await;
}

/// Run a single session over standard input and output, for development.
pub async fn serve_stdio<H: Handler>(handler: Arc<H>, opts: ServeOptions) {
    serve_connection(tokio::io::stdin(), tokio::io::stdout(), handler, opts).await;
}
