//! Newline-delimited JSON-RPC framing for every connection (ADR-0017 d2).
//!
//! Readers enforce the message size limit: an oversized message is drained to
//! the next newline and reported, and the connection stays open. Writers
//! drain a bounded queue to the socket.

use std::io;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::jsonrpc::parser::{self, ParseError};
use crate::jsonrpc::serializer;
use crate::jsonrpc::types::Message;

/// One frame read from a connection.
#[derive(Debug, PartialEq)]
pub enum Frame {
    Line(Vec<u8>),
    /// A message over the limit, already drained.
    TooLarge,
    Eof,
}

/// Read up to the next newline, keeping at most `max` bytes. A final line
/// without a newline is returned as a frame before `Eof`.
pub async fn read_frame<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max: usize,
    buf: &mut Vec<u8>,
) -> io::Result<Frame> {
    buf.clear();
    let mut too_large = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(match (too_large, buf.is_empty()) {
                (true, _) => Frame::TooLarge,
                (false, true) => Frame::Eof,
                (false, false) => Frame::Line(std::mem::take(buf)),
            });
        }
        let newline = available.iter().position(|b| *b == b'\n');
        let chunk = &available[..newline.unwrap_or(available.len())];
        if !too_large {
            if buf.len() + chunk.len() > max {
                too_large = true;
                buf.clear();
            } else {
                buf.extend_from_slice(chunk);
            }
        }
        let used = chunk.len() + usize::from(newline.is_some());
        reader.consume(used);
        if newline.is_some() {
            return Ok(if too_large {
                Frame::TooLarge
            } else {
                Frame::Line(std::mem::take(buf))
            });
        }
    }
}

/// What a reader reports for one frame. `None` for blank lines, which are
/// skipped.
pub fn decode(frame: Frame, max: usize) -> Option<Result<Message, ParseError>> {
    match frame {
        Frame::Eof => None,
        Frame::TooLarge => Some(Err(ParseError::too_large(max))),
        Frame::Line(bytes) => {
            let Ok(text) = std::str::from_utf8(&bytes) else {
                return Some(Err(ParseError::not_utf8()));
            };
            let text = text.trim();
            if text.is_empty() {
                return None;
            }
            Some(parser::parse(text))
        }
    }
}

/// Drain `rx` to `writer`, one message per line, until the queue closes or
/// the socket fails.
pub async fn write_loop<W: AsyncWrite + Unpin>(mut writer: W, mut rx: mpsc::Receiver<Message>) {
    while let Some(message) = rx.recv().await {
        let Ok(mut line) = serializer::serialize(&message) else {
            continue;
        };
        line.push('\n');
        if writer.write_all(line.as_bytes()).await.is_err() {
            break;
        }
    }
    let _ = writer.shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::BufReader;

    async fn frames(input: &[u8], max: usize) -> Vec<Frame> {
        // A small buffer, so lines span several reads.
        let mut r = BufReader::with_capacity(4, input);
        let mut buf = Vec::new();
        let mut out = Vec::new();
        loop {
            let f = read_frame(&mut r, max, &mut buf).await.unwrap();
            let eof = f == Frame::Eof;
            out.push(f);
            if eof {
                return out;
            }
        }
    }

    #[tokio::test]
    async fn lines_oversize_and_eof() {
        let got = frames(b"{\"a\":1}\nxxxxxxxxxxxxxxxxxxxx\nok\ntail", 10).await;
        assert_eq!(
            got,
            vec![
                Frame::Line(b"{\"a\":1}".to_vec()),
                Frame::TooLarge,
                Frame::Line(b"ok".to_vec()),
                Frame::Line(b"tail".to_vec()),
                Frame::Eof,
            ]
        );
    }

    #[test]
    fn decoding() {
        assert!(decode(Frame::Line(b"  \r".to_vec()), 10).is_none());
        let e = decode(Frame::TooLarge, 10).unwrap().unwrap_err();
        assert_eq!(e.rpc_error().code, -32600);
        let e = decode(Frame::Line(vec![0xff, 0xfe]), 10)
            .unwrap()
            .unwrap_err();
        assert_eq!(e.rpc_error().code, -32700);
        let m = decode(
            Frame::Line(br#"{"jsonrpc":"2.0","method":"ping","id":1}"#.to_vec()),
            99,
        );
        assert!(matches!(m, Some(Ok(Message::Request(_)))));
    }
}
