use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::net::UnixStream;
use tracing::{debug, warn};

/// Connect to a server's Unix socket with retry.
///
/// Server sockets are created by systemd at boot via socket activation.
/// The server process starts on first connection, so there may be a brief
/// delay before it's ready to accept.
pub async fn connect_to_server(path: &str, retries: u32) -> Result<UnixStream> {
    let socket_path = Path::new(path);
    let mut attempt = 0;

    loop {
        match UnixStream::connect(socket_path).await {
            Ok(stream) => {
                debug!(path = %socket_path.display(), "connected to server socket");
                return Ok(stream);
            }
            Err(e) => {
                attempt += 1;
                if attempt > retries {
                    return Err(e).with_context(|| {
                        format!(
                            "failed to connect to server socket after {retries} attempts: {}",
                            socket_path.display()
                        )
                    });
                }
                warn!(
                    path = %socket_path.display(),
                    attempt,
                    retries,
                    error = %e,
                    "retrying server connection"
                );
                tokio::time::sleep(Duration::from_millis(200 * attempt as u64)).await;
            }
        }
    }
}
