//! kbi-apply's request loop.
//!
//! Requests arrive on two sockets. Each connection's peer is checked
//! against its socket's rule; each request is read, checked and answered in
//! turn, and recorded in the audit log. Requests are handled one at a time
//! across all connections, so host changes never interleave.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kbi_apply_protocol::{
    check, read_frame, write_frame, Channel, Envelope, FrameError, Reply, RequestType,
};
use serde_json::{json, Value};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Mutex;
use tokio::task::JoinSet;
use tracing::{error, info, warn};

use crate::approval::{self, Approval};
use crate::audit::AuditLog;
use crate::checks::{check_profile, check_unit};
use crate::outputs::{FileSpec, Outputs, Systemctl, Systemd};
use crate::peer::{self, Peer, PeerRules};
use crate::requests::{parse, ProfileRequest, UnitRequest};

/// The longest an unprocessed message is quoted in the audit log.
const AUDIT_QUOTE: usize = 1024;

#[derive(Debug, Clone)]
pub struct ApplyConfig {
    /// Accepted requests and output hashes: `/var/lib/kbi/apply`.
    pub state_dir: PathBuf,
    /// `/var/lib/kbi/audit/apply.log`.
    pub audit_log: PathBuf,
    /// The only directories kbi-apply writes generated files under.
    pub output_roots: Vec<PathBuf>,
    /// Root's approval records: `/etc/kbi/approvals`.
    pub approvals_dir: PathBuf,
    /// Installed packages: `/var/lib/kbi/packages`.
    pub packages_dir: PathBuf,
    pub rules: PeerRules,
    /// Exit after this long with no connection; systemd starts kbi-apply
    /// again on the next one.
    pub idle_exit: Option<Duration>,
    /// A connection that sends nothing for this long is closed.
    pub read_timeout: Duration,
}

impl ApplyConfig {
    /// The configuration of an installed kbi-apply.
    pub fn installed() -> Self {
        ApplyConfig {
            state_dir: PathBuf::from("/var/lib/kbi/apply"),
            audit_log: PathBuf::from("/var/lib/kbi/audit/apply.log"),
            output_roots: vec![
                PathBuf::from("/etc/systemd/system"),
                PathBuf::from("/etc/kbi/generated"),
                PathBuf::from("/etc/kbi/sampling"),
            ],
            approvals_dir: PathBuf::from("/etc/kbi/approvals"),
            packages_dir: PathBuf::from("/var/lib/kbi/packages"),
            rules: PeerRules {
                admin_uid: 0,
                units_gid: peer::group_gid("kbi-apply-units"),
            },
            idle_exit: Some(Duration::from_secs(60)),
            read_timeout: Duration::from_secs(30),
        }
    }
}

/// What kbi-apply needs from the request types' renderers: the files a
/// stored request produces, or why it no longer passes. The renderers are
/// added in Phase 4a sections 3 and 4.
pub trait Render: Send {
    fn render(&self, kind: &str, request: &Value) -> Result<Vec<FileSpec>, Vec<String>>;
}

/// No renderers yet: every stored request is left in place.
pub struct NoRenderers;

impl Render for NoRenderers {
    fn render(&self, kind: &str, _request: &Value) -> Result<Vec<FileSpec>, Vec<String>> {
        Err(vec![format!(
            "no renderer for {kind} requests in this build"
        )])
    }
}

/// Handles checked requests, one at a time.
pub struct Handler {
    outputs: Outputs,
    render: Box<dyn Render>,
    approvals_dir: PathBuf,
    packages_dir: PathBuf,
}

impl Handler {
    fn handle(&mut self, request: &Envelope, _peer: &Peer) -> Reply {
        match request.kind {
            RequestType::Rerender => self.rerender(),
            RequestType::Unit | RequestType::PerAgentUnit => self.unit(request),
            RequestType::Profile => self.profile(request),
            other => Reply::rejected(vec![format!(
                "{} requests are not available in this build yet",
                other.name()
            )]),
        }
    }

    /// The approval record of the server a request names, once the name is
    /// known to be valid, so the record's path cannot leave its directory.
    fn approval_for(&self, body: &Value) -> Result<Approval, Vec<String>> {
        let server = body
            .get("server")
            .and_then(Value::as_str)
            .unwrap_or_default();
        kbi_names::validate_package_server_name(server)
            .map_err(|e| vec![format!("server {server:?}: {e}")])?;
        approval::load(&self.approvals_dir, server).map_err(|e| vec![e])
    }

    /// A `unit` or `per-agent-unit` request, checked in full.
    fn unit(&mut self, request: &Envelope) -> Reply {
        let checked = parse::<UnitRequest>(&request.body).and_then(|req| {
            let approval = self.approval_for(&request.body)?;
            check_unit(&req, request.kind, &approval, &self.packages_dir)
        });
        match checked {
            Err(reasons) => Reply::rejected(reasons),
            Ok(()) => Reply::rejected(vec![
                "the request passes every check; rendering units arrives in Phase 4a section 4"
                    .into(),
            ]),
        }
    }

    /// A `profile` request, checked in full.
    fn profile(&mut self, request: &Envelope) -> Reply {
        let checked = parse::<ProfileRequest>(&request.body).and_then(|req| {
            let approval = self.approval_for(&request.body)?;
            check_profile(&req, &approval)
        });
        match checked {
            Err(reasons) => Reply::rejected(reasons),
            Ok(()) => Reply::rejected(vec![
                "the request passes every check; writing profiles arrives in Phase 4a section 4"
                    .into(),
            ]),
        }
    }

    /// Re-apply every stored request through the current renderers
    /// (ADR-0008 d15). A request that no longer passes keeps its existing
    /// files and is reported; the others are brought up to date.
    fn rerender(&mut self) -> Reply {
        let records = match self.outputs.records() {
            Ok(r) => r,
            Err(e) => return Reply::rejected(vec![e]),
        };
        let mut rerendered = Vec::new();
        let mut failed = Vec::new();
        let mut notes = Vec::new();
        for (key, record) in records {
            let label = format!("{}/{}", key.kind, key.name);
            match self.render.render(&key.kind, &record.request) {
                Err(reasons) => failed.push(json!({ "record": label, "reasons": reasons })),
                Ok(files) => match self.outputs.apply(&key, &record.request, files) {
                    Ok(applied) => {
                        notes.extend(applied.notes());
                        rerendered.push(json!({ "record": label, "changed": applied.changed() }));
                    }
                    Err(e) => failed.push(json!({ "record": label, "reasons": [e] })),
                },
            }
        }
        Reply::accepted(Some(json!({
            "rerendered": rerendered,
            "failed": failed,
            "notes": notes,
        })))
    }
}

struct Shared {
    rules: PeerRules,
    audit: AuditLog,
    read_timeout: Duration,
    handler: Mutex<Handler>,
}

impl Shared {
    /// Record a request. A record that cannot be written goes to the
    /// journal in full instead, so it is never lost silently.
    fn audit(&self, channel: Channel, peer: &Peer, request: &Value, reply: &Reply) {
        let record = AuditLog::record(
            channel_name(channel),
            peer.uid,
            peer.pid,
            request,
            reply.accepted,
            &reply.reasons,
        );
        if let Err(e) = self.audit.append(&record) {
            error!(error = %e, record = %record, "cannot write the apply audit log");
        }
    }
}

fn channel_name(c: Channel) -> &'static str {
    match c {
        Channel::Units => "units",
        Channel::Admin => "admin",
    }
}

/// How an unprocessable message is quoted in the audit log.
fn quote(bytes: &[u8]) -> Value {
    let end = bytes.len().min(AUDIT_QUOTE);
    json!({ "unparsed": String::from_utf8_lossy(&bytes[..end]) })
}

async fn send(stream: &mut UnixStream, reply: &Reply) -> io::Result<()> {
    let body = serde_json::to_vec(reply)?;
    write_frame(stream, &body)
        .await
        .map_err(|e| io::Error::other(e.to_string()))
}

async fn connection(shared: Arc<Shared>, channel: Channel, mut stream: UnixStream) {
    let peer = match peer::of(&stream) {
        Ok(p) => p,
        Err(e) => {
            warn!(error = %e, "refusing a connection without peer credentials");
            return;
        }
    };
    if !shared.rules.allows(channel, &peer) {
        let reply = Reply::rejected(vec![format!(
            "uid {} may not use the {} socket",
            peer.uid,
            channel_name(channel)
        )]);
        shared.audit(channel, &peer, &Value::Null, &reply);
        let _ = send(&mut stream, &reply).await;
        return;
    }
    loop {
        let frame = tokio::time::timeout(shared.read_timeout, read_frame(&mut stream)).await;
        let bytes = match frame {
            Err(_) | Ok(Ok(None)) => return,
            Ok(Ok(Some(bytes))) => bytes,
            Ok(Err(FrameError::Io(_))) => return,
            Ok(Err(e)) => {
                // Oversized or empty: answered, then the connection is
                // closed, because the stream cannot be resynchronised.
                let reply = Reply::rejected(vec![e.to_string()]);
                shared.audit(channel, &peer, &Value::Null, &reply);
                let _ = send(&mut stream, &reply).await;
                return;
            }
        };
        let (request, reply) = match check(&bytes, channel) {
            Ok(envelope) => {
                let mut handler = shared.handler.lock().await;
                // Nothing changes the host unless it can be recorded.
                let reply = match shared.audit.writable() {
                    Ok(()) => handler.handle(&envelope, &peer),
                    Err(e) => {
                        error!(error = %e, path = %shared.audit.path().display(), "the apply audit log cannot be written; refusing requests");
                        Reply::rejected(vec![format!(
                            "kbi-apply's audit log cannot be written ({e}); no request is carried out until it can"
                        )])
                    }
                };
                (envelope.body, reply)
            }
            Err(e) => (quote(&bytes), Reply::rejected(vec![e.to_string()])),
        };
        shared.audit(channel, &peer, &request, &reply);
        if send(&mut stream, &reply).await.is_err() {
            return;
        }
    }
}

async fn accept(listener: &Option<UnixListener>) -> io::Result<UnixStream> {
    match listener {
        Some(l) => l.accept().await.map(|(s, _)| s),
        None => std::future::pending().await,
    }
}

/// Serve requests on the `units` and `admin` sockets until idle, with the
/// real systemd and the built-in renderers.
pub async fn serve(
    units: Option<UnixListener>,
    admin: Option<UnixListener>,
    config: ApplyConfig,
) -> io::Result<()> {
    serve_with(
        units,
        admin,
        config,
        Box::new(Systemctl),
        Box::new(NoRenderers),
    )
    .await
}

/// [`serve`], with the systemd and renderers given. Tests record systemd
/// calls instead of making them.
pub async fn serve_with(
    units: Option<UnixListener>,
    admin: Option<UnixListener>,
    config: ApplyConfig,
    systemd: Box<dyn Systemd>,
    render: Box<dyn Render>,
) -> io::Result<()> {
    let outputs = Outputs::new(
        config.state_dir.clone(),
        config.output_roots.clone(),
        systemd,
    );
    let shared = Arc::new(Shared {
        rules: config.rules.clone(),
        audit: AuditLog::new(config.audit_log.clone()),
        read_timeout: config.read_timeout,
        handler: Mutex::new(Handler {
            outputs,
            render,
            approvals_dir: config.approvals_dir.clone(),
            packages_dir: config.packages_dir.clone(),
        }),
    });
    let mut connections = JoinSet::new();
    loop {
        let idle = async {
            match config.idle_exit {
                Some(d) => tokio::time::sleep(d).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            accepted = accept(&units) => {
                let stream = accepted?;
                connections.spawn(connection(shared.clone(), Channel::Units, stream));
            }
            accepted = accept(&admin) => {
                let stream = accepted?;
                connections.spawn(connection(shared.clone(), Channel::Admin, stream));
            }
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
            _ = idle, if connections.is_empty() => {
                info!("idle; exiting until the next request");
                return Ok(());
            }
        }
    }
}
