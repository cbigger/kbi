//! The driver: all of the kernel's I/O, around the I/O-free router
//! (ADR-0017 d1 to d5).
//!
//! One task runs the router. It takes one event at a time from a single
//! inbox, hands the router an [`Input`], and carries out the [`Output`]s:
//!
//! - every connection has a reader task, which frames and parses input into
//!   the inbox, and a writer task, which drains a bounded queue;
//! - a full writer queue closes that connection only;
//! - session sockets are connected, NSS lookups run and timers wait in
//!   spawned tasks, which report back through the inbox;
//! - audit records go, in decision order, to a dedicated queue drained to the
//!   journal. That queue is the one place the router task waits.

pub mod cache;
pub mod framing;
pub mod startup;

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};

use kbi_names::derived;
use kbi_tiers::TierConfig;
use tokio::io::BufReader;
use tokio::net::unix::OwnedReadHalf;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc::{self, error::TrySendError};
use tokio::task::JoinHandle;
use tracing::{debug, error, info, warn};

use crate::config::KernelConfig;
use crate::jsonrpc::parser::ParseError;
use crate::jsonrpc::types::Message;
use crate::permissions::{self, peercred};
use crate::router::{
    AuditRecord, Catalog, CloseReason, ConnId, Dest, Input, Output, PeerInfo, Router,
    RouterSettings, SessionId, SessionTarget,
};
use crate::systemd::dbus;
use framing::{decode, read_frame, write_loop, Frame};

/// Events waiting for the router task.
const INBOX: usize = 1024;
/// Audit records waiting for the journal.
const AUDIT_QUEUE: usize = 4096;

/// Everything the driver needs.
#[derive(Debug, Clone)]
pub struct DriverConfig {
    pub settings: RouterSettings,
    /// Root of the socket layout: `/run/kbi` on an installed system. Tests
    /// point it at a temporary directory.
    pub run_dir: PathBuf,
    pub max_message_bytes: usize,
    pub writer_queue: usize,
    /// The kernel's own UID, which has full access (ADR-0018 d16).
    pub kernel_uid: u32,
    /// Where listing caches are kept (ADR-0015 d2).
    pub listing_cache: PathBuf,
    /// Ask systemd why a server could not be reached (ADR-0017 d10). Off in
    /// tests, whose servers are not systemd units.
    pub unit_diagnosis: bool,
    pub catalog: Catalog,
    pub tiers: TierConfig,
}

impl DriverConfig {
    /// The configuration of an installed kernel.
    pub fn installed(config: &KernelConfig) -> Self {
        DriverConfig {
            settings: RouterSettings::from(config),
            run_dir: PathBuf::from(derived::RUN_DIR),
            max_message_bytes: config.limits.max_message_bytes as usize,
            writer_queue: config.limits.writer_queue_messages as usize,
            // SAFETY: getuid cannot fail.
            kernel_uid: unsafe { libc::getuid() },
            listing_cache: config.paths.listing_cache.clone(),
            unit_diagnosis: true,
            catalog: startup::shipped_catalog(),
            tiers: startup::load_tiers(&config.paths.tiers),
        }
    }
}

/// The socket a session target connects to (ADR-0011 d1), under `run_dir`.
pub fn socket_path(run_dir: &Path, target: &SessionTarget) -> PathBuf {
    let fixed = match target {
        SessionTarget::System { server } => derived::system_server_socket(server),
        SessionTarget::Installed { server } => derived::installed_server_socket(server),
        SessionTarget::PerAgent { server, user } if server == "core-fs" => {
            derived::core_fs_socket(user)
        }
        SessionTarget::PerAgent { server, user } => derived::per_agent_server_socket(server, user),
    };
    let relative = fixed
        .strip_prefix(derived::RUN_DIR)
        .expect("derived socket paths are under the run directory");
    run_dir.join(relative)
}

/// How long an account lookup may take (Phase 3 plan section 3). NSS can
/// block on directory services; a lookup that has not finished by then is
/// reported as failed: a connect is refused, and a refresh keeps the current
/// permissions until the next cycle.
pub const LOOKUP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Run a blocking account lookup off the router, within `timeout`. A lookup
/// that times out keeps its blocking thread until it returns; its result is
/// discarded.
async fn lookup<F>(timeout: std::time::Duration, f: F) -> Result<crate::router::Permissions, String>
where
    F: FnOnce() -> Result<crate::router::Permissions, String> + Send + 'static,
{
    match tokio::time::timeout(timeout, tokio::task::spawn_blocking(f)).await {
        Ok(Ok(result)) => result,
        Ok(Err(e)) => Err(format!("lookup task failed: {e}")),
        Err(_) => Err(format!("account lookup timed out after {timeout:?}")),
    }
}

/// The unit base name that runs a session target.
pub fn unit_base(target: &SessionTarget) -> String {
    match target {
        SessionTarget::System { server } => derived::system_unit(server),
        SessionTarget::Installed { server } => derived::installed_unit(server),
        SessionTarget::PerAgent { server, user } if server == "core-fs" => {
            derived::core_fs_unit_instance(user)
        }
        SessionTarget::PerAgent { server, user } => derived::per_agent_unit_instance(server, user),
    }
}

/// The command root runs to clear a target's failed units.
pub fn reset_command(target: &SessionTarget) -> String {
    match target {
        SessionTarget::PerAgent { server, user } => {
            format!("kbi server reset {server} --agent {user}")
        }
        other => format!("kbi server reset {}", other.server()),
    }
}

/// Why a target's units cannot be reached, according to systemd.
async fn unit_cause(target: &SessionTarget) -> Option<String> {
    let base = unit_base(target);
    let (socket, service) = dbus::server_units(&base).await?;
    dbus::diagnose(&base, &socket, &service, &reset_command(target))
}

/// Which side a connection is on.
#[derive(Debug, Clone, Copy)]
enum Peer {
    Agent(ConnId),
    Session(SessionId),
}

impl Peer {
    fn input(self, parsed: Result<Message, ParseError>) -> Input {
        match (self, parsed) {
            (Peer::Agent(conn), Ok(message)) => Input::AgentMessage { conn, message },
            (Peer::Agent(conn), Err(error)) => Input::AgentMalformed { conn, error },
            (Peer::Session(session), Ok(message)) => Input::SessionMessage { session, message },
            (Peer::Session(session), Err(error)) => Input::SessionMalformed { session, error },
        }
    }

    fn closed(self, reason: CloseReason) -> Input {
        match self {
            Peer::Agent(conn) => Input::AgentClosed { conn, reason },
            Peer::Session(session) => Input::SessionClosed { session, reason },
        }
    }
}

enum Event {
    Input(Input),
    /// A session's socket connected.
    SessionStream {
        session: SessionId,
        stream: UnixStream,
    },
}

/// A live connection: its writer queue and its reader task.
struct Conn {
    tx: mpsc::Sender<Message>,
    reader: JoinHandle<()>,
}

impl Conn {
    /// Stop reading. Queued messages are still written, then the socket
    /// closes.
    fn close(self) {
        self.reader.abort();
    }
}

struct Driver {
    run_dir: PathBuf,
    max_message_bytes: usize,
    writer_queue: usize,
    kernel_uid: u32,
    unit_diagnosis: bool,
    events: mpsc::Sender<Event>,
    audit: mpsc::Sender<AuditRecord>,
    cache: mpsc::UnboundedSender<cache::CacheOp>,
    agents: HashMap<ConnId, Conn>,
    sessions: HashMap<SessionId, Conn>,
    /// Sessions being connected; a connection that completes after the
    /// router gave up on it is dropped.
    opening: HashSet<SessionId>,
    next_conn: u64,
}

/// Run the kernel on `listener` (kernel.sock) until `shutdown` completes.
pub async fn run(
    listener: UnixListener,
    config: DriverConfig,
    shutdown: impl Future<Output = ()>,
) -> io::Result<()> {
    let (events_tx, mut events) = mpsc::channel(INBOX);
    let (audit_tx, audit_rx) = mpsc::channel(AUDIT_QUEUE);
    let audit_task = tokio::spawn(audit_loop(audit_rx));
    let (cache_tx, cache_rx) = mpsc::unbounded_channel();
    let cache_task = tokio::spawn(cache::writer_loop(config.listing_cache.clone(), cache_rx));
    let mut router = Router::new(config.settings);
    let mut driver = Driver {
        run_dir: config.run_dir,
        max_message_bytes: config.max_message_bytes,
        writer_queue: config.writer_queue.max(1),
        kernel_uid: config.kernel_uid,
        unit_diagnosis: config.unit_diagnosis,
        events: events_tx,
        audit: audit_tx,
        cache: cache_tx,
        agents: HashMap::new(),
        sessions: HashMap::new(),
        opening: HashSet::new(),
        next_conn: 1,
    };
    driver
        .process(
            &mut router,
            Input::CatalogUpdated {
                catalog: config.catalog,
            },
        )
        .await;
    driver
        .process(
            &mut router,
            Input::TiersUpdated {
                tiers: config.tiers,
            },
        )
        .await;
    let dir = config.listing_cache.clone();
    let documents = tokio::task::spawn_blocking(move || cache::load_all(&dir))
        .await
        .unwrap_or_default();
    for (server, document) in documents {
        driver
            .process(&mut router, Input::ListingCacheLoaded { server, document })
            .await;
    }

    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => driver.accept(&mut router, stream).await,
                Err(e) => warn!(error = %e, "accept failed"),
            },
            Some(event) = events.recv() => driver.event(&mut router, event).await,
        }
    }
    info!("kernel shutting down");
    let agents = driver.agents.drain().map(|(_, c)| c);
    for conn in agents.chain(driver.sessions.drain().map(|(_, c)| c)) {
        conn.close();
    }
    drop(driver);
    let _ = audit_task.await;
    // Pending cache writes finish before the kernel exits.
    let _ = cache_task.await;
    Ok(())
}

/// A server's log message to the journal, at the nearest tracing level.
fn server_log(
    server: &str,
    session: SessionId,
    level: &str,
    logger: Option<&str>,
    data: &serde_json::Value,
) {
    let logger = logger.unwrap_or("");
    let session = session.to_string();
    match level {
        "debug" => {
            debug!(target: "kbi::server", %server, %session, logger, mcp_level = level, %data, "server log")
        }
        "info" | "notice" => {
            info!(target: "kbi::server", %server, %session, logger, mcp_level = level, %data, "server log")
        }
        "warning" => {
            warn!(target: "kbi::server", %server, %session, logger, mcp_level = level, %data, "server log")
        }
        _ => {
            error!(target: "kbi::server", %server, %session, logger, mcp_level = level, %data, "server log")
        }
    }
}

async fn audit_loop(mut rx: mpsc::Receiver<AuditRecord>) {
    while let Some(record) = rx.recv().await {
        info!(target: "kbi::audit", event = record.event.as_str(), detail = %record.detail, "audit");
    }
}

/// Read frames from a connection into the inbox until it closes.
async fn read_loop(half: OwnedReadHalf, max: usize, peer: Peer, events: mpsc::Sender<Event>) {
    let mut reader = BufReader::new(half);
    let mut buf = Vec::new();
    loop {
        let frame = read_frame(&mut reader, max, &mut buf).await;
        let input = match frame {
            Ok(Frame::Eof) | Err(_) => {
                let _ = events
                    .send(Event::Input(peer.closed(CloseReason::Eof)))
                    .await;
                return;
            }
            Ok(frame) => match decode(frame, max) {
                Some(parsed) => peer.input(parsed),
                None => continue,
            },
        };
        if events.send(Event::Input(input)).await.is_err() {
            return;
        }
    }
}

impl Driver {
    fn spawn_conn(&self, peer: Peer, stream: UnixStream) -> Conn {
        let (read_half, write_half) = stream.into_split();
        let (tx, rx) = mpsc::channel(self.writer_queue);
        tokio::spawn(write_loop(write_half, rx));
        let reader = tokio::spawn(read_loop(
            read_half,
            self.max_message_bytes,
            peer,
            self.events.clone(),
        ));
        Conn { tx, reader }
    }

    async fn accept(&mut self, router: &mut Router, stream: UnixStream) {
        let peer = match peercred::extract(&stream) {
            Ok(c) => PeerInfo {
                uid: c.uid,
                gid: c.gid,
                pid: c.pid,
            },
            Err(e) => {
                warn!(error = %e, "refusing a connection without peer credentials");
                return;
            }
        };
        let conn = ConnId(self.next_conn);
        self.next_conn += 1;
        let c = self.spawn_conn(Peer::Agent(conn), stream);
        self.agents.insert(conn, c);
        self.process(router, Input::AgentConnected { conn, peer })
            .await;
    }

    async fn event(&mut self, router: &mut Router, event: Event) {
        match event {
            Event::Input(input) => self.process(router, input).await,
            Event::SessionStream { session, stream } => {
                if !self.opening.remove(&session) {
                    debug!(%session, "dropping a connection the router no longer wants");
                    return;
                }
                let c = self.spawn_conn(Peer::Session(session), stream);
                self.sessions.insert(session, c);
                self.process(router, Input::SessionConnected { session })
                    .await;
            }
        }
    }

    /// Hand `input` to the router and carry out its outputs. Closures the
    /// outputs cause are fed back before anything else.
    async fn process(&mut self, router: &mut Router, input: Input) {
        let mut queue = VecDeque::from([input]);
        while let Some(input) = queue.pop_front() {
            match &input {
                Input::AgentClosed { conn, .. } => {
                    self.agents.remove(conn);
                }
                Input::SessionClosed { session, .. } => {
                    self.sessions.remove(session);
                }
                Input::SessionConnectFailed { session, .. } => {
                    self.opening.remove(session);
                }
                _ => {}
            }
            for output in router.handle(input) {
                self.execute(output, &mut queue).await;
            }
        }
    }

    async fn execute(&mut self, output: Output, queue: &mut VecDeque<Input>) {
        match output {
            Output::Send { dest, message } => self.send(dest, message, queue),
            Output::ResolvePermissions { conn, uid } => {
                let events = self.events.clone();
                let kernel_uid = self.kernel_uid;
                tokio::spawn(async move {
                    let resolved = lookup(LOOKUP_TIMEOUT, move || {
                        permissions::resolve(uid, kernel_uid)
                    })
                    .await;
                    let input = match resolved {
                        Ok(permissions) => Input::PermissionsResolved { conn, permissions },
                        Err(reason) => Input::PermissionsFailed { conn, reason },
                    };
                    let _ = events.send(Event::Input(input)).await;
                });
            }
            Output::RefreshPermissions { uid } => {
                let events = self.events.clone();
                let kernel_uid = self.kernel_uid;
                tokio::spawn(async move {
                    let result = lookup(LOOKUP_TIMEOUT, move || {
                        permissions::resolve(uid, kernel_uid)
                    })
                    .await;
                    let input = Input::PermissionsRefreshed { uid, result };
                    let _ = events.send(Event::Input(input)).await;
                });
            }
            Output::OpenSession { session, target } => {
                self.opening.insert(session);
                let path = socket_path(&self.run_dir, &target);
                let events = self.events.clone();
                let diagnose = self.unit_diagnosis;
                tokio::spawn(async move {
                    let event = match UnixStream::connect(&path).await {
                        Ok(stream) => Event::SessionStream { session, stream },
                        Err(e) => {
                            let mut reason = format!("{}: {e}", path.display());
                            if diagnose {
                                if let Some(cause) = unit_cause(&target).await {
                                    reason = format!("{reason}; {cause}");
                                }
                            }
                            Event::Input(Input::SessionConnectFailed { session, reason })
                        }
                    };
                    let _ = events.send(event).await;
                });
            }
            Output::CloseSession { session } => {
                self.opening.remove(&session);
                if let Some(c) = self.sessions.remove(&session) {
                    c.close();
                }
            }
            Output::CloseAgent { conn } => {
                if let Some(c) = self.agents.remove(&conn) {
                    c.close();
                }
            }
            Output::StartTimer { timer, after } => {
                let events = self.events.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(after).await;
                    let _ = events.send(Event::Input(Input::TimerFired { timer })).await;
                });
            }
            Output::WriteListingCache { server, document } => {
                let _ = self.cache.send(cache::CacheOp::Write { server, document });
            }
            Output::DeleteListingCache { server } => {
                let _ = self.cache.send(cache::CacheOp::Delete { server });
            }
            Output::ServerLog {
                server,
                session,
                level,
                logger,
                data,
            } => server_log(&server, session, &level, logger.as_deref(), &data),
            Output::Audit(record) => {
                // The one wait: losing audit records is worse than a pause.
                let _ = self.audit.send(record).await;
            }
        }
    }

    /// Queue a message without waiting. A full queue closes that connection
    /// only, and the router is told (ADR-0017 d3).
    fn send(&mut self, dest: Dest, message: Message, queue: &mut VecDeque<Input>) {
        let full = match dest {
            Dest::Agent(conn) => try_queue(self.agents.get(&conn), message),
            Dest::Session(session) => try_queue(self.sessions.get(&session), message),
        };
        if !full {
            return;
        }
        let (removed, peer) = match dest {
            Dest::Agent(conn) => (self.agents.remove(&conn), Peer::Agent(conn)),
            Dest::Session(session) => (self.sessions.remove(&session), Peer::Session(session)),
        };
        if let Some(c) = removed {
            warn!(?peer, "writer queue full; closing the connection");
            c.close();
            queue.push_back(peer.closed(CloseReason::QueueFull));
        }
    }
}

/// Queue `message`; returns whether the queue was full. A connection that is
/// already closing is ignored: its reader reports the close.
fn try_queue(conn: Option<&Conn>, message: Message) -> bool {
    let Some(conn) = conn else {
        return false;
    };
    matches!(conn.tx.try_send(message), Err(TrySendError::Full(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_lookup_that_hangs_is_reported_as_failed() {
        let hung = lookup(std::time::Duration::from_millis(20), || {
            std::thread::sleep(std::time::Duration::from_millis(500));
            Ok(crate::router::Permissions::default())
        })
        .await;
        assert_eq!(hung.unwrap_err(), "account lookup timed out after 20ms");
        let quick = lookup(LOOKUP_TIMEOUT, || Ok(crate::router::Permissions::default())).await;
        assert!(quick.is_ok());
        let failed = lookup(LOOKUP_TIMEOUT, || {
            Err("group lookup failed for alice".into())
        })
        .await;
        assert_eq!(failed.unwrap_err(), "group lookup failed for alice");
    }

    #[test]
    fn socket_paths_follow_the_layout_under_the_run_dir() {
        let root = Path::new("/tmp/t");
        let p = |t| socket_path(root, &t);
        assert_eq!(
            p(SessionTarget::System {
                server: "policy".into()
            }),
            root.join("system/policy.sock")
        );
        assert_eq!(
            p(SessionTarget::Installed {
                server: "postgres".into()
            }),
            root.join("servers/postgres.sock")
        );
        assert_eq!(
            p(SessionTarget::PerAgent {
                server: "core-fs".into(),
                user: "alice".into()
            }),
            root.join("agents/alice/core-fs.sock")
        );
        let alice = SessionTarget::PerAgent {
            server: "core-fs".into(),
            user: "alice".into(),
        };
        assert_eq!(unit_base(&alice), "kbi-core-fs@alice");
        assert_eq!(
            reset_command(&alice),
            "kbi server reset core-fs --agent alice"
        );
        let policy = SessionTarget::System {
            server: "policy".into(),
        };
        assert_eq!(unit_base(&policy), "kbi-policy");
        assert_eq!(reset_command(&policy), "kbi server reset policy");
        assert_eq!(
            socket_path(
                Path::new(derived::RUN_DIR),
                &SessionTarget::Installed {
                    server: "postgres".into()
                }
            ),
            derived::installed_server_socket("postgres")
        );
    }
}
