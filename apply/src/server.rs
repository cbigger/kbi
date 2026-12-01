//! kbi-apply's request loop.
//!
//! Requests arrive on two sockets. Each connection's peer is checked
//! against its socket's rule; each request is read, checked and answered in
//! turn, and recorded in the audit log. Requests are handled one at a time
//! across all connections, so host changes never interleave.

use std::io;
use std::os::unix::io::OwnedFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kbi_apply_protocol::{
    check, read_frame_fds, write_frame, Channel, Envelope, Frame, FrameError, Reply, RequestType,
};
use serde_json::{json, Value};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Mutex;
use tokio::task::JoinSet;
use tracing::{error, info, warn};

use crate::audit::AuditLog;
use crate::layout::Layout;
use crate::outputs::{Applied, Outputs, RecordKey, Systemctl, Systemd};
use crate::package::{self, PackageConfig};
use crate::peer::{self, Peer, PeerRules};
use crate::render::{Render, Renderer};
use crate::verify::{unit_files, SystemdAnalyze, Verify};

/// The longest an unprocessed message is quoted in the audit log.
const AUDIT_QUOTE: usize = 1024;

#[derive(Debug, Clone)]
pub struct ApplyConfig {
    /// Accepted requests and output hashes: `/var/lib/kbi/apply`.
    pub state_dir: PathBuf,
    /// `/var/lib/kbi/audit/apply.log`.
    pub audit_log: PathBuf,
    /// Where everything else is: outputs, records root reads, packages.
    pub layout: Layout,
    pub rules: PeerRules,
    /// Exit after this long with no connection; systemd starts kbi-apply
    /// again on the next one.
    pub idle_exit: Option<Duration>,
    /// A connection that sends nothing for this long is closed; so is a
    /// package archive that sends nothing for this long (ADR-0043 d9).
    pub read_timeout: Duration,
    /// Quarantine expiry and the archive limits.
    pub packages: PackageConfig,
}

impl ApplyConfig {
    /// The configuration of an installed kbi-apply.
    pub fn installed() -> Self {
        ApplyConfig {
            state_dir: PathBuf::from("/var/lib/kbi/apply"),
            audit_log: PathBuf::from("/var/lib/kbi/audit/apply.log"),
            layout: Layout::installed(),
            rules: PeerRules {
                admin_uid: 0,
                units_gid: peer::group_gid("kbi-apply-units"),
            },
            idle_exit: Some(Duration::from_secs(60)),
            read_timeout: Duration::from_secs(30),
            packages: PackageConfig::default(),
        }
    }
}

/// Handles checked requests, one at a time.
pub struct Handler {
    outputs: Outputs,
    render: Box<dyn Render>,
    verify: Box<dyn Verify>,
    layout: crate::layout::Layout,
    packages: PackageConfig,
}

/// What an applied request did, for the reply and the audit log.
fn summary(key: &RecordKey, applied: &Applied) -> Value {
    let paths =
        |v: &[PathBuf]| -> Vec<String> { v.iter().map(|p| p.display().to_string()).collect() };
    json!({
        "record": format!("{}/{}", key.kind, key.name),
        "written": paths(&applied.written),
        "unchanged": paths(&applied.unchanged),
        "removed": paths(&applied.removed),
        "notes": applied.notes(),
    })
}

impl Handler {
    /// Handle one checked request. Only `stage-package` takes a descriptor;
    /// one sent with anything else is closed and the request rejected
    /// (ADR-0043 d8).
    async fn handle(&mut self, request: &Envelope, _peer: &Peer, fds: Vec<OwnedFd>) -> Reply {
        if request.kind == RequestType::StagePackage {
            return self.stage(&request.body, fds).await;
        }
        if !fds.is_empty() {
            return Reply::rejected(vec![format!(
                "a file descriptor was sent with a {} request; only stage-package takes one",
                request.kind.name()
            )]);
        }
        match request.kind {
            RequestType::Rerender => self.rerender(),
            RequestType::InstallPackage => {
                match package::install_request(&self.layout, &request.body) {
                    Ok(result) => Reply::accepted(Some(result)),
                    Err(reasons) => Reply::rejected(reasons),
                }
            }
            RequestType::Unit | RequestType::PerAgentUnit | RequestType::Profile => {
                match self.apply(request.kind.name(), &request.body) {
                    Ok((key, applied)) => Reply::accepted(Some(summary(&key, &applied))),
                    Err(reasons) => Reply::rejected(reasons),
                }
            }
            other => Reply::rejected(vec![format!(
                "{} requests are not available in this build yet",
                other.name()
            )]),
        }
    }

    /// Stage the archive passed as the request's one descriptor. The work
    /// runs on a blocking thread; the caller holds the one-request lock
    /// throughout (ADR-0043 d9).
    async fn stage(&mut self, body: &Value, mut fds: Vec<OwnedFd>) -> Reply {
        if let Err(reasons) = package::check_stage_request(body) {
            return Reply::rejected(reasons);
        }
        if fds.len() != 1 {
            return Reply::rejected(vec![format!(
                "a stage-package request needs exactly one file descriptor, the archive; it came with {}",
                fds.len()
            )]);
        }
        let archive = fds.remove(0);
        let layout = self.layout.clone();
        let cfg = self.packages.clone();
        match tokio::task::spawn_blocking(move || package::stage(&layout, &cfg, archive)).await {
            Ok(Ok(staged)) => Reply::accepted(Some(staged.to_json())),
            Ok(Err(reasons)) => Reply::rejected(reasons),
            Err(e) => Reply::rejected(vec![format!("staging failed: {e}")]),
        }
    }

    /// Check and render a request, verify its units, then write its files
    /// and store it. Nothing is written unless every step before passes.
    fn apply(&mut self, kind: &str, request: &Value) -> Result<(RecordKey, Applied), Vec<String>> {
        let files = self.render.render(kind, request)?;
        // The renderer has checked the server name; the record key checks it again.
        let server = request
            .get("server")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let key = RecordKey::new(kind, server).map_err(|e| vec![e])?;
        self.verify.verify(&unit_files(&files))?;
        let applied = self
            .outputs
            .apply(&key, request, files)
            .map_err(|e| vec![e])?;
        Ok((key, applied))
    }

    /// Re-apply every stored request through the current renderers. Each is
    /// checked again against the current ring floors and approval records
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
            match self.apply(&key.kind, &record.request) {
                Err(reasons) => failed.push(json!({ "record": label, "reasons": reasons })),
                Ok((_, applied)) => {
                    notes.extend(applied.notes());
                    rerendered.push(json!({ "record": label, "changed": applied.changed() }));
                }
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
            reply.result.as_ref(),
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
        // Every frame is read with recvmsg, so a descriptor is never dropped
        // unseen; only stage-package may carry one (ADR-0043 d8).
        let frame = tokio::time::timeout(shared.read_timeout, read_frame_fds(&stream)).await;
        let (bytes, fds) = match frame {
            Err(_) | Ok(Ok(None)) => return,
            Ok(Ok(Some(Frame { body, fds }))) => (body, fds),
            Ok(Err(FrameError::Io(_))) => return,
            Ok(Err(e)) => {
                // Oversized, empty or with too many descriptors: answered,
                // then the connection is closed, because the stream cannot
                // be resynchronised.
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
                    Ok(()) => handler.handle(&envelope, &peer, fds).await,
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
/// real systemd, the built-in renderers and `systemd-analyze verify`.
pub async fn serve(
    units: Option<UnixListener>,
    admin: Option<UnixListener>,
    config: ApplyConfig,
) -> io::Result<()> {
    let render = Box::new(Renderer::new(config.layout.clone()));
    serve_with(
        units,
        admin,
        config,
        Box::new(Systemctl),
        render,
        Box::new(SystemdAnalyze),
    )
    .await
}

/// [`serve`], with systemd, the renderers and the verifier given. Tests
/// record systemd calls instead of making them.
pub async fn serve_with(
    units: Option<UnixListener>,
    admin: Option<UnixListener>,
    config: ApplyConfig,
    systemd: Box<dyn Systemd>,
    render: Box<dyn Render>,
    verify: Box<dyn Verify>,
) -> io::Result<()> {
    let outputs = Outputs::new(
        config.state_dir.clone(),
        config.layout.output_roots(),
        systemd,
    );
    let layout = config.layout.clone();
    let shared = Arc::new(Shared {
        rules: config.rules.clone(),
        audit: AuditLog::new(config.audit_log.clone()),
        read_timeout: config.read_timeout,
        handler: Mutex::new(Handler {
            outputs,
            render,
            verify,
            layout,
            packages: config.packages.clone(),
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
