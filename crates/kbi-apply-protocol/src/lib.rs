//! The kbi-apply protocol (ADR-0008 d2, d10, d11; architecture.md 3.4).
//!
//! - **Framing.** Each message is a 4-byte big-endian length followed by
//!   that many bytes of JSON, at most [`MAX_MESSAGE`] (64 KiB).
//! - **Requests** are JSON objects whose `type` names the request. Which
//!   socket a request arrives on decides which types are allowed.
//! - **Every string** in a request, keys included, is refused if it contains
//!   a control character.
//! - **Replies** are synchronous: accepted, or rejected with reasons.
//! - **File descriptors.** kbi-apply reads with `recvmsg`, so a descriptor
//!   sent as SCM_RIGHTS with a frame's bytes is received, never silently
//!   dropped. Only `stage-package` takes one: the package archive
//!   (ADR-0010 d8, ADR-0043 d8).
//!
//! The request bodies themselves are typed and parsed strictly by kbi-apply,
//! type by type.

use std::io;
use std::os::unix::io::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, Interest};
use tokio::net::UnixStream;

/// Largest message in either direction (ADR-0008 d2).
pub const MAX_MESSAGE: usize = 64 * 1024;

/// The most file descriptors received with one frame. More are a protocol
/// error: the kernel closes those that do not fit, and the stream cannot be
/// trusted after that.
pub const MAX_FDS: usize = 4;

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
    #[error("more than {MAX_FDS} file descriptors were sent with one message")]
    TooManyFds,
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

/// One message as kbi-apply receives it: the body, and any file descriptors
/// that arrived with its bytes.
#[derive(Debug)]
pub struct Frame {
    pub body: Vec<u8>,
    pub fds: Vec<OwnedFd>,
}

/// A control buffer for `recvmsg`, aligned for `cmsghdr`.
#[repr(C, align(8))]
struct ControlBuf([u8; 64]);

/// One `recvmsg` of at most `buf.len()` bytes. Descriptors that arrive are
/// pushed to `fds`, close-on-exec.
fn recv_some(fd: RawFd, buf: &mut [u8], fds: &mut Vec<OwnedFd>) -> io::Result<(usize, bool)> {
    // SAFETY: CMSG_SPACE is a pure size computation.
    let space =
        unsafe { libc::CMSG_SPACE((MAX_FDS * std::mem::size_of::<RawFd>()) as u32) } as usize;
    let mut control = ControlBuf([0; 64]);
    debug_assert!(space <= control.0.len());
    let mut iov = libc::iovec {
        iov_base: buf.as_mut_ptr().cast(),
        iov_len: buf.len(),
    };
    // SAFETY: a zeroed msghdr is valid; the pointers set below outlive the call.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control.0.as_mut_ptr().cast();
    msg.msg_controllen = space as _;
    // SAFETY: fd is an open socket; msg describes valid buffers.
    let n = unsafe { libc::recvmsg(fd, &mut msg, libc::MSG_CMSG_CLOEXEC) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the kernel filled msg_control up to msg_controllen; the CMSG
    // macros walk only within it.
    unsafe {
        let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let data = libc::CMSG_DATA(cmsg) as *const RawFd;
                let len = (*cmsg).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                for i in 0..len / std::mem::size_of::<RawFd>() {
                    fds.push(OwnedFd::from_raw_fd(std::ptr::read_unaligned(data.add(i))));
                }
            }
            cmsg = libc::CMSG_NXTHDR(&msg, cmsg);
        }
    }
    Ok((n as usize, msg.msg_flags & libc::MSG_CTRUNC != 0))
}

/// Fill `buf` exactly, receiving descriptors on the way. `Ok(false)` is a
/// clean end of stream before the first byte.
async fn recv_exact(
    stream: &UnixStream,
    buf: &mut [u8],
    fds: &mut Vec<OwnedFd>,
) -> Result<bool, FrameError> {
    let mut filled = 0;
    while filled < buf.len() {
        stream.readable().await?;
        let got = stream.try_io(Interest::READABLE, || {
            recv_some(stream.as_raw_fd(), &mut buf[filled..], fds)
        });
        match got {
            Ok((_, true)) => return Err(FrameError::TooManyFds),
            Ok((0, _)) if filled == 0 => return Ok(false),
            Ok((0, _)) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into()),
            Ok((n, _)) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(true)
}

/// Read one message from a Unix socket with `recvmsg`, with any descriptors
/// sent alongside it. Each call reads exactly one frame's bytes, so a
/// descriptor is always attributed to the frame it was sent with.
/// `Ok(None)` is a clean end of stream between messages.
pub async fn read_frame_fds(stream: &UnixStream) -> Result<Option<Frame>, FrameError> {
    let mut fds = Vec::new();
    let mut len = [0u8; 4];
    if !recv_exact(stream, &mut len, &mut fds).await? {
        return Ok(None);
    }
    let len = u32::from_be_bytes(len) as usize;
    if len == 0 {
        return Err(FrameError::Empty);
    }
    if len > MAX_MESSAGE {
        return Err(FrameError::TooLarge(len));
    }
    let mut body = vec![0u8; len];
    if !recv_exact(stream, &mut body, &mut fds).await? {
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
    }
    Ok(Some(Frame { body, fds }))
}

/// One `sendmsg` of `buf`, with `fd` attached as SCM_RIGHTS.
fn send_with_fd(sock: RawFd, buf: &[u8], fd: RawFd) -> io::Result<usize> {
    let mut control = ControlBuf([0; 64]);
    // SAFETY: CMSG_SPACE is a pure size computation.
    let space = unsafe { libc::CMSG_SPACE(std::mem::size_of::<RawFd>() as u32) } as usize;
    let mut iov = libc::iovec {
        iov_base: buf.as_ptr() as *mut _,
        iov_len: buf.len(),
    };
    // SAFETY: a zeroed msghdr is valid; the pointers set below outlive the call.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control.0.as_mut_ptr().cast();
    msg.msg_controllen = space as _;
    // SAFETY: the control buffer holds one cmsghdr with room for one fd.
    unsafe {
        let cmsg = libc::CMSG_FIRSTHDR(&msg);
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<RawFd>() as u32) as _;
        std::ptr::write_unaligned(libc::CMSG_DATA(cmsg) as *mut RawFd, fd);
    }
    // SAFETY: sock is an open socket; msg describes valid buffers.
    let n = unsafe { libc::sendmsg(sock, &msg, libc::MSG_NOSIGNAL) };
    if n < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(n as usize)
    }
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
    read_reply(&mut stream).await
}

/// Send one request with a file descriptor attached, such as a
/// `stage-package` request and its archive, and wait for the reply. The
/// descriptor travels with the frame's first bytes.
pub async fn call_with_fd(socket: &Path, request: &Value, fd: BorrowedFd<'_>) -> io::Result<Reply> {
    let mut stream = UnixStream::connect(socket).await?;
    let body = serde_json::to_vec(request)?;
    if body.len() > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            FrameError::TooLarge(body.len()).to_string(),
        ));
    }
    let mut frame = (body.len() as u32).to_be_bytes().to_vec();
    frame.extend_from_slice(&body);
    let sent = loop {
        stream.writable().await?;
        match stream.try_io(Interest::WRITABLE, || {
            send_with_fd(stream.as_raw_fd(), &frame, fd.as_raw_fd())
        }) {
            Ok(n) => break n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
            Err(e) => return Err(e),
        }
    };
    stream.write_all(&frame[sent..]).await?;
    stream.flush().await?;
    read_reply(&mut stream).await
}

async fn read_reply(stream: &mut UnixStream) -> io::Result<Reply> {
    let reply = read_frame(stream)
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
    use std::os::unix::io::AsFd;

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

    /// Send `frame` with `fds` attached to its first byte.
    fn send_fds(sock: RawFd, frame: &[u8], fds: &[RawFd]) {
        let mut control = ControlBuf([0; 64]);
        let space = unsafe { libc::CMSG_SPACE(std::mem::size_of_val(fds) as u32) } as usize;
        assert!(space <= control.0.len());
        let mut iov = libc::iovec {
            iov_base: frame.as_ptr() as *mut _,
            iov_len: frame.len(),
        };
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control.0.as_mut_ptr().cast();
        msg.msg_controllen = space as _;
        unsafe {
            let cmsg = libc::CMSG_FIRSTHDR(&msg);
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(std::mem::size_of_val(fds) as u32) as _;
            std::ptr::copy_nonoverlapping(
                fds.as_ptr(),
                libc::CMSG_DATA(cmsg) as *mut RawFd,
                fds.len(),
            );
            assert_eq!(libc::sendmsg(sock, &msg, 0), frame.len() as isize);
        }
    }

    fn framed(body: &[u8]) -> Vec<u8> {
        let mut f = (body.len() as u32).to_be_bytes().to_vec();
        f.extend_from_slice(body);
        f
    }

    #[tokio::test]
    async fn descriptors_arrive_with_their_own_frame() {
        let (mut client, server) = UnixStream::pair().unwrap();
        let file = tempfile::tempfile().unwrap();
        // A plain frame, then one carrying a descriptor, then a plain one.
        client.write_all(&framed(b"{\"n\":1}")).await.unwrap();
        send_fds(
            client.as_raw_fd(),
            &framed(b"{\"n\":2}"),
            &[file.as_raw_fd()],
        );
        client.write_all(&framed(b"{\"n\":3}")).await.unwrap();
        drop(client);
        let one = read_frame_fds(&server).await.unwrap().unwrap();
        assert_eq!(one.body, b"{\"n\":1}");
        assert!(one.fds.is_empty());
        let two = read_frame_fds(&server).await.unwrap().unwrap();
        assert_eq!(two.body, b"{\"n\":2}");
        assert_eq!(two.fds.len(), 1);
        // The received descriptor is the same open file, close-on-exec.
        let mut a: libc::stat = unsafe { std::mem::zeroed() };
        let mut b: libc::stat = unsafe { std::mem::zeroed() };
        unsafe {
            libc::fstat(file.as_raw_fd(), &mut a);
            libc::fstat(two.fds[0].as_raw_fd(), &mut b);
        }
        assert_eq!((a.st_dev, a.st_ino), (b.st_dev, b.st_ino));
        let flags = unsafe { libc::fcntl(two.fds[0].as_raw_fd(), libc::F_GETFD) };
        assert_ne!(flags & libc::FD_CLOEXEC, 0);
        let three = read_frame_fds(&server).await.unwrap().unwrap();
        assert!(three.fds.is_empty());
        assert!(read_frame_fds(&server).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn too_many_descriptors_are_a_protocol_error() {
        let (client, server) = UnixStream::pair().unwrap();
        let files: Vec<_> = (0..MAX_FDS + 1)
            .map(|_| tempfile::tempfile().unwrap())
            .collect();
        let raw: Vec<RawFd> = files.iter().map(|f| f.as_raw_fd()).collect();
        send_fds(client.as_raw_fd(), &framed(b"{}"), &raw);
        assert!(matches!(
            read_frame_fds(&server).await,
            Err(FrameError::TooManyFds)
        ));
    }

    #[tokio::test]
    async fn framing_limits_hold_over_recvmsg_too() {
        let (mut client, server) = UnixStream::pair().unwrap();
        client
            .write_all(&((MAX_MESSAGE + 1) as u32).to_be_bytes())
            .await
            .unwrap();
        assert!(matches!(
            read_frame_fds(&server).await,
            Err(FrameError::TooLarge(_))
        ));
        let (mut client, server) = UnixStream::pair().unwrap();
        client.write_all(&10u32.to_be_bytes()).await.unwrap();
        client.write_all(b"short").await.unwrap();
        drop(client);
        assert!(matches!(
            read_frame_fds(&server).await,
            Err(FrameError::Io(_))
        ));
    }

    #[tokio::test]
    async fn call_with_fd_delivers_the_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("admin.sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let frame = read_frame_fds(&s).await.unwrap().unwrap();
            let n = frame.fds.len();
            let body = serde_json::to_vec(&Reply::accepted(Some(json!({ "fds": n })))).unwrap();
            write_frame(&mut s, &body).await.unwrap();
            frame.body
        });
        let file = tempfile::tempfile().unwrap();
        let reply = call_with_fd(&path, &json!({"type":"stage-package"}), file.as_fd())
            .await
            .unwrap();
        assert_eq!(reply.result, Some(json!({ "fds": 1 })));
        assert_eq!(server.await.unwrap(), br#"{"type":"stage-package"}"#);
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
