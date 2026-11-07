use bytes::BytesMut;
use serde::de::Error as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

use crate::jsonrpc::{parser, types::Message};

/// Errors from the framed stream layer.
#[derive(Debug, thiserror::Error)]
pub enum StreamError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON-RPC parse error: {0}")]
    Parse(#[from] parser::ParseError),

    #[error("serialization error: {0}")]
    Serialize(#[from] serde_json::Error),

    #[error("connection closed")]
    Closed,

    #[error("message too large: {size} bytes (max {max})")]
    MessageTooLarge { size: usize, max: usize },
}

/// Maximum size of a single JSON-RPC message (16 MiB).
const MAX_MESSAGE_SIZE: usize = 16 * 1024 * 1024;

/// Read half of a framed JSON-RPC stream over a Unix socket.
///
/// Uses newline-delimited JSON: each message is a single line terminated by `\n`.
pub struct FramedReader {
    reader: OwnedReadHalf,
    buf: BytesMut,
}

impl FramedReader {
    pub fn new(reader: OwnedReadHalf) -> Self {
        Self {
            reader,
            buf: BytesMut::with_capacity(8192),
        }
    }

    /// Read the next complete JSON-RPC message from the stream.
    ///
    /// Returns `None` on clean EOF.
    pub async fn read_message(&mut self) -> Result<Option<Message>, StreamError> {
        loop {
            // Check if we already have a complete line in the buffer.
            if let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
                let line = self.buf.split_to(pos + 1);
                let text = std::str::from_utf8(&line[..pos]).map_err(|e| {
                    StreamError::Parse(parser::ParseError::InvalidJson(serde_json::Error::custom(
                        e,
                    )))
                })?;

                if text.trim().is_empty() {
                    continue;
                }

                let msg = parser::parse(text)?;
                return Ok(Some(msg));
            }

            if self.buf.len() > MAX_MESSAGE_SIZE {
                return Err(StreamError::MessageTooLarge {
                    size: self.buf.len(),
                    max: MAX_MESSAGE_SIZE,
                });
            }

            // Read more data from the socket.
            let n = self.reader.read_buf(&mut self.buf).await?;
            if n == 0 {
                if self.buf.is_empty() {
                    return Ok(None);
                }
                // Partial message at EOF — try to parse what we have.
                let text = std::str::from_utf8(&self.buf).map_err(|e| {
                    StreamError::Parse(parser::ParseError::InvalidJson(serde_json::Error::custom(
                        e,
                    )))
                })?;
                if text.trim().is_empty() {
                    return Ok(None);
                }
                let msg = parser::parse(text)?;
                self.buf.clear();
                return Ok(Some(msg));
            }
        }
    }
}

/// Write half of a framed JSON-RPC stream over a Unix socket.
pub struct FramedWriter {
    writer: OwnedWriteHalf,
}

impl FramedWriter {
    pub fn new(writer: OwnedWriteHalf) -> Self {
        Self { writer }
    }

    /// Write a serialized JSON-RPC message followed by a newline.
    pub async fn write_message(&mut self, msg: &Message) -> Result<(), StreamError> {
        let json = crate::jsonrpc::serializer::serialize(msg)?;
        self.write_raw(&json).await
    }

    /// Write a raw JSON string followed by a newline.
    pub async fn write_raw(&mut self, json: &str) -> Result<(), StreamError> {
        self.writer.write_all(json.as_bytes()).await?;
        self.writer.write_all(b"\n").await?;
        self.writer.flush().await?;
        Ok(())
    }
}
