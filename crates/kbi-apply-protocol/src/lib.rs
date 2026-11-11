//! The kbi-apply protocol (ADR-0008 d2, d10, d11; architecture.md 3.4).
//!
//! - **Framing.** Each message is a 4-byte big-endian length followed by
//!   that many bytes of JSON, at most [`MAX_MESSAGE`] (64 KiB).
//! - **Requests** are JSON objects whose `type` names the request. Which
//!   socket a request arrives on decides which types are allowed.
//! - **Every string** in a request, keys included, is refused if it contains
//!   a control character.
//! - **Replies** are synchronous: accepted, or rejected with reasons.
//!
//! The request bodies themselves are typed and parsed strictly by kbi-apply,
//! type by type.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::UnixStream;

/// Largest message in either direction (ADR-0008 d2).
pub const MAX_MESSAGE: usize = 64 * 1024;

/// The two sockets kbi-apply listens on (ADR-0008 d11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Channel {
    /// `/run/kbi/apply-units.sock`: policy, as a member of `kbi-apply-units`.
    Units,
    /// `/run/kbi/apply-admin.sock`: the root CLI, peer uid 0.
    Admin,
}

/// Every request type, by its wire name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RequestType {
    /// A shared server's units (ADR-0008 d1).
    Unit,
    /// A per-agent server's template units (ADR-0020 d13).
    PerAgentUnit,
    /// A server's sampling profile (ADR-0010 d17).
    Profile,
    /// Unpack an archive, passed as a file descriptor, into quarantine.
    StagePackage,
    /// Install a staged package by digest.
    InstallPackage,
    /// Apply an agent record (ADR-0009 d3, d7).
    ApplyAgent,
    RemoveAgent,
    UninstallServer,
    /// Re-render every stored request (ADR-0008 d15).
    Rerender,
}

impl RequestType {
    pub const ALL: [RequestType; 9] = [
        RequestType::Unit,
        RequestType::PerAgentUnit,
        RequestType::Profile,
        RequestType::StagePackage,
        RequestType::InstallPackage,
        RequestType::ApplyAgent,
        RequestType::RemoveAgent,
        RequestType::UninstallServer,
        RequestType::Rerender,
    ];

    pub fn name(self) -> &'static str {
        match self {
            RequestType::Unit => "unit",
            RequestType::PerAgentUnit => "per-agent-unit",
            RequestType::Profile => "profile",
            RequestType::StagePackage => "stage-package",
            RequestType::InstallPackage => "install-package",
            RequestType::ApplyAgent => "apply-agent",
            RequestType::RemoveAgent => "remove-agent",
            RequestType::UninstallServer => "uninstall-server",
            RequestType::Rerender => "rerender",
        }
    }

    pub fn parse(name: &str) -> Option<RequestType> {
        RequestType::ALL.into_iter().find(|t| t.name() == name)
    }

    /// The socket this request type is accepted on (architecture.md 3.4).
    pub fn channel(self) -> Channel {
        match self {
            RequestType::Unit | RequestType::PerAgentUnit | RequestType::Profile => Channel::Units,
            _ => Channel::Admin,
        }
    }
}

/// Why a message was refused before its body was looked at.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EnvelopeError {
    #[error("message is not valid JSON: {0}")]
    NotJson(String),
    #[error("a request must be a JSON object")]
    NotAnObject,
    #[error("a request needs a string \"type\"")]
    NoType,
    #[error("unknown request type {0:?}")]
    UnknownType(String),
    #[error("{0} requests are not accepted on this socket")]
    WrongChannel(&'static str),
    #[error("control character in a string at {0}")]
    ControlCharacter(String),
}

/// A checked request: its type, and the whole object for the type's own
/// strict parser.
#[derive(Debug, Clone, PartialEq)]
pub struct Envelope {
    pub kind: RequestType,
    pub body: Value,
}

fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

/// Every string in `v`, keys included, must be free of control characters.
fn check_strings(v: &Value, at: &str) -> Result<(), EnvelopeError> {
    match v {
        Value::String(s) if has_control(s) => Err(EnvelopeError::ControlCharacter(at.to_string())),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .try_for_each(|(i, item)| check_strings(item, &format!("{at}[{i}]"))),
        Value::Object(map) => map.iter().try_for_each(|(k, item)| {
            if has_control(k) {
                return Err(EnvelopeError::ControlCharacter(format!("{at} (a key)")));
            }
            check_strings(item, &format!("{at}.{k}"))
        }),
        _ => Ok(()),
    }
}

/// Check a message's envelope as it arrived on `channel`.
pub fn check(bytes: &[u8], channel: Channel) -> Result<Envelope, EnvelopeError> {
    let body: Value =
        serde_json::from_slice(bytes).map_err(|e| EnvelopeError::NotJson(e.to_string()))?;
    let Value::Object(map) = &body else {
        return Err(EnvelopeError::NotAnObject);
    };
    check_strings(&body, "$")?;
    let name = map
        .get("type")
        .and_then(Value::as_str)
        .ok_or(EnvelopeError::NoType)?;
    let kind = RequestType::parse(name).ok_or_else(|| EnvelopeError::UnknownType(name.into()))?;
    if kind.channel() != channel {
        return Err(EnvelopeError::WrongChannel(kind.name()));
    }
    Ok(Envelope { kind, body })
}

/// kbi-apply's answer to one request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    pub accepted: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    /// Request-specific output, such as a staged package's digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
}

impl Reply {
    pub fn accepted(result: Option<Value>) -> Reply {
        Reply {
            accepted: true,
            reasons: Vec::new(),
            result,
        }
    }

    pub fn rejected(reasons: Vec<String>) -> Reply {
        Reply {
            accepted: false,
            reasons,
            result: None,
        }
    }
}

#[derive(Debug, Error)]
pub enum FrameError {
    #[error("message of {0} bytes exceeds the {MAX_MESSAGE}-byte limit")]
    TooLarge(usize),
    #[error("empty message")]
    Empty,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Read one message. `Ok(None)` is a clean end of stream between messages.
pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> Result<Option<Vec<u8>>, FrameError> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len).await {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_be_bytes(len) as usize;
    if len == 0 {
        return Err(FrameError::Empty);
    }
    if len > MAX_MESSAGE {
        // The body is not read: the connection is closed after the reply.
        return Err(FrameError::TooLarge(len));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await?;
    Ok(Some(body))
}

/// Write one message.
pub async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, body: &[u8]) -> Result<(), FrameError> {
    if body.is_empty() {
        return Err(FrameError::Empty);
    }
    if body.len() > MAX_MESSAGE {
        return Err(FrameError::TooLarge(body.len()));
    }
    w.write_all(&(body.len() as u32).to_be_bytes()).await?;
    w.write_all(body).await?;
    w.flush().await?;
    Ok(())
}

/// Send one request to kbi-apply at `socket` and wait for the reply.
pub async fn call(socket: &Path, request: &Value) -> io::Result<Reply> {
    let mut stream = UnixStream::connect(socket).await?;
    let body = serde_json::to_vec(request)?;
    write_frame(&mut stream, &body)
        .await
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
    let reply = read_frame(&mut stream)
        .await
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "kbi-apply closed without a reply",
            )
        })?;
    serde_json::from_slice(&reply).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn frames_round_trip_and_limits_hold() {
        let (mut a, mut b) = tokio::io::duplex(1 << 20);
        write_frame(&mut a, b"{\"type\":\"rerender\"}")
            .await
            .unwrap();
        assert_eq!(
            read_frame(&mut b).await.unwrap().unwrap(),
            b"{\"type\":\"rerender\"}"
        );
        drop(a);
        assert!(
            read_frame(&mut b).await.unwrap().is_none(),
            "clean end of stream"
        );

        let (mut a, mut b) = tokio::io::duplex(1 << 20);
        a.write_all(&((MAX_MESSAGE + 1) as u32).to_be_bytes())
            .await
            .unwrap();
        assert!(matches!(
            read_frame(&mut b).await,
            Err(FrameError::TooLarge(_))
        ));
        a.write_all(&0u32.to_be_bytes()).await.unwrap();
        assert!(matches!(read_frame(&mut b).await, Err(FrameError::Empty)));
        a.write_all(&10u32.to_be_bytes()).await.unwrap();
        a.write_all(b"short").await.unwrap();
        drop(a);
        assert!(
            matches!(read_frame(&mut b).await, Err(FrameError::Io(_))),
            "truncated body"
        );
        let (mut a, _b) = tokio::io::duplex(16);
        assert!(matches!(
            write_frame(&mut a, &vec![b'x'; MAX_MESSAGE + 1]).await,
            Err(FrameError::TooLarge(_))
        ));
    }

    #[test]
    fn envelopes_are_checked_strictly() {
        let ok = check(br#"{"type":"apply-agent","user":"alice"}"#, Channel::Admin).unwrap();
        assert_eq!(ok.kind, RequestType::ApplyAgent);
        assert_eq!(ok.body["user"], "alice");

        let cases: &[(&[u8], Channel, EnvelopeError)] = &[
            (
                b"not json",
                Channel::Admin,
                EnvelopeError::NotJson(String::new()),
            ),
            (b"[1]", Channel::Admin, EnvelopeError::NotAnObject),
            (br#"{"user":"a"}"#, Channel::Admin, EnvelopeError::NoType),
            (br#"{"type":7}"#, Channel::Admin, EnvelopeError::NoType),
            (
                br#"{"type":"format-disk"}"#,
                Channel::Admin,
                EnvelopeError::UnknownType("format-disk".into()),
            ),
            (
                br#"{"type":"unit"}"#,
                Channel::Admin,
                EnvelopeError::WrongChannel("unit"),
            ),
            (
                br#"{"type":"apply-agent"}"#,
                Channel::Units,
                EnvelopeError::WrongChannel("apply-agent"),
            ),
        ];
        for (bytes, channel, want) in cases {
            let got = check(bytes, *channel).unwrap_err();
            match (want, &got) {
                (EnvelopeError::NotJson(_), EnvelopeError::NotJson(_)) => {}
                _ => assert_eq!(&got, want),
            }
        }
    }

    #[test]
    fn control_characters_are_refused_everywhere() {
        for body in [
            json!({"type":"apply-agent","user":"ali\nce"}),
            json!({"type":"apply-agent","paths":["/ok","/bad\u{7f}"]}),
            json!({"type":"apply-agent","nested":{"deep":{"x":"\u{1b}[31m"}}}),
            json!({"type":"apply-agent","ke\ty":"v"}),
            json!({"type":"apply-agent","x":"\u{85}"}),
        ] {
            let bytes = serde_json::to_vec(&body).unwrap();
            assert!(
                matches!(
                    check(&bytes, Channel::Admin),
                    Err(EnvelopeError::ControlCharacter(_))
                ),
                "{body}"
            );
        }
    }

    #[test]
    fn every_type_has_one_channel_and_round_trips_its_name() {
        for t in RequestType::ALL {
            assert_eq!(RequestType::parse(t.name()), Some(t));
        }
        let units: Vec<_> = RequestType::ALL
            .into_iter()
            .filter(|t| t.channel() == Channel::Units)
            .collect();
        assert_eq!(
            units,
            [
                RequestType::Unit,
                RequestType::PerAgentUnit,
                RequestType::Profile
            ]
        );
    }

    #[test]
    fn replies_serialize_compactly() {
        assert_eq!(
            serde_json::to_value(Reply::accepted(None)).unwrap(),
            json!({"accepted": true})
        );
        assert_eq!(
            serde_json::to_value(Reply::rejected(vec!["no".into()])).unwrap(),
            json!({"accepted": false, "reasons": ["no"]})
        );
    }
}
