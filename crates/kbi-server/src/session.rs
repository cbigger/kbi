//! One MCP session per connection.
//!
//! The reader parses newline-delimited JSON-RPC and dispatches each request to
//! the handler in its own task, so a handler waiting on the client (for
//! example for sampling) never blocks the session. A single writer task owns
//! the output stream.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;
use tracing::{debug, warn};

use crate::rpc::{self, Incoming, RpcError};
use crate::{CORRELATED_METHODS, RELATED_REQUEST_ID_KEY};

/// A server's request and notification handler.
///
/// One handler serves every session. Use [`RequestContext::session`] or
/// [`SessionHandle::session_id`] to keep per-session state.
pub trait Handler: Send + Sync + 'static {
    /// Handle a request from the client and return its result.
    fn handle_request(
        &self,
        ctx: RequestContext,
        method: String,
        params: Value,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send;

    /// Handle a notification from the client. The default ignores it.
    fn handle_notification(
        &self,
        session: SessionHandle,
        method: String,
        params: Value,
    ) -> impl Future<Output = ()> + Send {
        let _ = (session, method, params);
        async {}
    }

    /// Called once when a session ends. The default does nothing.
    fn session_closed(&self, session: &SessionHandle) {
        let _ = session;
    }
}

type PendingMap = HashMap<String, oneshot::Sender<Result<Value, RpcError>>>;

struct Inner {
    id: u64,
    tx: mpsc::Sender<Value>,
    pending: Mutex<PendingMap>,
    next_request: AtomicU64,
    closed: AtomicBool,
}

/// Handle to a session, for sending requests and notifications to the client.
#[derive(Clone)]
pub struct SessionHandle {
    inner: Arc<Inner>,
}

/// Key used to match a response ID against a pending request.
fn id_key(id: &Value) -> String {
    id.to_string()
}

impl SessionHandle {
    fn new(id: u64, tx: mpsc::Sender<Value>) -> Self {
        SessionHandle {
            inner: Arc::new(Inner {
                id,
                tx,
                pending: Mutex::new(HashMap::new()),
                next_request: AtomicU64::new(1),
                closed: AtomicBool::new(false),
            }),
        }
    }

    /// A number identifying this session within the server process.
    pub fn session_id(&self) -> u64 {
        self.inner.id
    }

    /// Whether the session has ended.
    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::Acquire)
    }

    /// Send a request to the client and wait for its response.
    ///
    /// Requests sent this way carry no related request ID. Use
    /// [`RequestContext::request`] from inside a handler for sampling and
    /// elicitation.
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        if self.is_closed() {
            return Err(RpcError::session_closed());
        }
        let n = self.inner.next_request.fetch_add(1, Ordering::Relaxed);
        let id = json!(format!("srv-{n}"));
        let (done, wait) = oneshot::channel();
        self.inner
            .pending
            .lock()
            .expect("pending lock")
            .insert(id_key(&id), done);
        if self
            .inner
            .tx
            .send(rpc::request(id.clone(), method, params))
            .await
            .is_err()
        {
            self.inner
                .pending
                .lock()
                .expect("pending lock")
                .remove(&id_key(&id));
            return Err(RpcError::session_closed());
        }
        wait.await
            .unwrap_or_else(|_| Err(RpcError::session_closed()))
    }

    /// Send a notification to the client.
    pub async fn notify(&self, method: &str, params: Value) -> Result<(), RpcError> {
        self.inner
            .tx
            .send(rpc::notification(method, params))
            .await
            .map_err(|_| RpcError::session_closed())
    }

    async fn send(&self, msg: Value) {
        let _ = self.inner.tx.send(msg).await;
    }

    fn complete(&self, id: &Value, result: Result<Value, RpcError>) {
        let waiter = self
            .inner
            .pending
            .lock()
            .expect("pending lock")
            .remove(&id_key(id));
        match waiter {
            Some(w) => {
                let _ = w.send(result);
            }
            None => {
                debug!(session = self.inner.id, id = %id, "response for unknown request ignored")
            }
        }
    }

    fn close(&self) {
        self.inner.closed.store(true, Ordering::Release);
        // Dropping the senders fails every waiting request with "session closed".
        self.inner.pending.lock().expect("pending lock").clear();
    }
}

/// Context of a request being handled.
#[derive(Clone)]
pub struct RequestContext {
    session: SessionHandle,
    request_id: Value,
}

impl RequestContext {
    /// The session the request arrived on.
    pub fn session(&self) -> &SessionHandle {
        &self.session
    }

    /// The ID of the request being handled.
    pub fn request_id(&self) -> &Value {
        &self.request_id
    }

    /// Send a request to the client on behalf of the request being handled.
    ///
    /// For sampling and elicitation, `_meta["dev.kbi/relatedRequestId"]` is
    /// set to this request's ID, so the kernel can attribute it (ADR-0007 d11).
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let params = if CORRELATED_METHODS.contains(&method) {
            with_related_request_id(params, &self.request_id)
        } else {
            params
        };
        self.session.request(method, params).await
    }

    /// Send a notification to the client, for example progress.
    pub async fn notify(&self, method: &str, params: Value) -> Result<(), RpcError> {
        self.session.notify(method, params).await
    }
}

/// Insert the related request ID into `params._meta`.
fn with_related_request_id(params: Value, id: &Value) -> Value {
    let mut params = match params {
        Value::Object(o) => Value::Object(o),
        _ => json!({}),
    };
    let meta = params
        .as_object_mut()
        .expect("params is an object")
        .entry("_meta")
        .or_insert_with(|| json!({}));
    if !meta.is_object() {
        *meta = json!({});
    }
    meta.as_object_mut()
        .expect("_meta is an object")
        .insert(RELATED_REQUEST_ID_KEY.to_string(), id.clone());
    params
}

/// Outcome of reading one line.
enum Line {
    Message(Vec<u8>),
    TooLong,
    Eof,
}

/// Read one newline-terminated line, refusing lines longer than `max`.
/// An oversized line is drained to its newline so the session can continue.
async fn read_line<R: AsyncBufRead + Unpin>(reader: &mut R, max: usize) -> std::io::Result<Line> {
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let buf = reader.fill_buf().await?;
        if buf.is_empty() {
            return Ok(if too_long {
                Line::TooLong
            } else if line.is_empty() {
                Line::Eof
            } else {
                Line::Message(line)
            });
        }
        let (chunk, found) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (&buf[..i], Some(i + 1)),
            None => (buf, None),
        };
        if !too_long {
            if line.len() + chunk.len() > max {
                too_long = true;
                line.clear();
            } else {
                line.extend_from_slice(chunk);
            }
        }
        let consumed = found.unwrap_or(buf.len());
        reader.consume(consumed);
        if found.is_some() {
            return Ok(if too_long {
                Line::TooLong
            } else {
                Line::Message(line)
            });
        }
    }
}

/// Run one session until the client closes the connection.
pub(crate) async fn run<H, R, W>(
    handler: Arc<H>,
    mut reader: R,
    mut writer: W,
    max_message_bytes: usize,
    id: u64,
) where
    H: Handler,
    R: AsyncBufRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (tx, mut rx) = mpsc::channel::<Value>(1024);
    let session = SessionHandle::new(id, tx);

    // The writer stops on an explicit shutdown, after draining what is queued,
    // because handlers may keep SessionHandle clones (and so senders) alive.
    let (shutdown, mut shutdown_rx) = oneshot::channel::<()>();
    let writer_task = tokio::spawn(async move {
        async fn write_one<W: AsyncWrite + Unpin>(writer: &mut W, msg: &Value) -> bool {
            let mut bytes = match serde_json::to_vec(msg) {
                Ok(b) => b,
                Err(e) => {
                    warn!(error = %e, "failed to serialize outgoing message");
                    return true;
                }
            };
            bytes.push(b'\n');
            writer.write_all(&bytes).await.is_ok() && writer.flush().await.is_ok()
        }
        loop {
            tokio::select! {
                msg = rx.recv() => match msg {
                    Some(m) => if !write_one(&mut writer, &m).await { return },
                    None => return,
                },
                _ = &mut shutdown_rx => {
                    while let Ok(m) = rx.try_recv() {
                        if !write_one(&mut writer, &m).await { return }
                    }
                    return;
                }
            }
        }
    });

    let in_flight: Arc<Mutex<HashMap<String, AbortHandle>>> = Arc::new(Mutex::new(HashMap::new()));

    loop {
        let line = match read_line(&mut reader, max_message_bytes).await {
            Ok(Line::Message(l)) => l,
            Ok(Line::TooLong) => {
                session
                    .send(rpc::response(
                        Value::Null,
                        Err(RpcError::invalid_request("message too large")),
                    ))
                    .await;
                continue;
            }
            Ok(Line::Eof) | Err(_) => break,
        };
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let value: Value = match serde_json::from_slice(&line) {
            Ok(v) => v,
            Err(e) => {
                session
                    .send(rpc::response(
                        Value::Null,
                        Err(RpcError::parse_error(e.to_string())),
                    ))
                    .await;
                continue;
            }
        };

        match rpc::classify(value) {
            Incoming::Request { id, method, params } => {
                if method == "ping" {
                    session.send(rpc::response(id, Ok(json!({})))).await;
                    continue;
                }
                let ctx = RequestContext {
                    session: session.clone(),
                    request_id: id.clone(),
                };
                let h = handler.clone();
                let s = session.clone();
                let key = id_key(&id);
                let registry = in_flight.clone();
                let task_key = key.clone();
                // Hold the lock across spawn and insert, so the task cannot
                // try to remove its entry before it exists.
                let mut map = in_flight.lock().expect("in-flight lock");
                let task = tokio::spawn(async move {
                    let result = h.handle_request(ctx, method, params).await;
                    registry.lock().expect("in-flight lock").remove(&task_key);
                    s.send(rpc::response(id, result)).await;
                });
                map.insert(key, task.abort_handle());
            }
            Incoming::Notification { method, params } => {
                if method == "notifications/cancelled" {
                    if let Some(rid) = params.get("requestId") {
                        if let Some(task) = in_flight
                            .lock()
                            .expect("in-flight lock")
                            .remove(&id_key(rid))
                        {
                            // The cancelled request gets no response (MCP cancellation).
                            task.abort();
                        }
                    }
                }
                let h = handler.clone();
                let s = session.clone();
                tokio::spawn(async move { h.handle_notification(s, method, params).await });
            }
            Incoming::Response { id, result } => session.complete(&id, result),
            Incoming::Invalid { id, reason } => {
                session
                    .send(rpc::response(id, Err(RpcError::invalid_request(reason))))
                    .await;
            }
        }
    }

    for (_, task) in in_flight.lock().expect("in-flight lock").drain() {
        task.abort();
    }
    session.close();
    handler.session_closed(&session);
    drop(session);
    let _ = shutdown.send(());
    let _ = writer_task.await;
}
