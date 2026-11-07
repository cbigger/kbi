use std::sync::Arc;
use std::time::Duration;

use kbi_server::{
    serve, serve_connection, Handler, RequestContext, RpcError, ServeOptions, SessionHandle,
};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::mpsc;

struct TestHandler {
    notes: mpsc::UnboundedSender<(u64, String)>,
}

impl Handler for TestHandler {
    async fn handle_request(
        &self,
        ctx: RequestContext,
        method: String,
        params: Value,
    ) -> Result<Value, RpcError> {
        match method.as_str() {
            "echo" => Ok(params),
            "whoami" => Ok(json!(ctx.session().session_id())),
            "sample" => {
                ctx.request("sampling/createMessage", json!({ "messages": [] }))
                    .await
            }
            "plain" => ctx.session().request("roots/list", json!({})).await,
            "slow" => {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Ok(json!("finished"))
            }
            other => Err(RpcError::method_not_found(other)),
        }
    }

    async fn handle_notification(&self, session: SessionHandle, method: String, _params: Value) {
        let _ = self.notes.send((session.session_id(), method));
    }
}

struct Client {
    reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    writer: tokio::net::unix::OwnedWriteHalf,
}

impl Client {
    fn new(stream: UnixStream) -> Self {
        let (r, w) = stream.into_split();
        Client {
            reader: BufReader::new(r),
            writer: w,
        }
    }
    async fn send_raw(&mut self, line: &str) {
        self.writer.write_all(line.as_bytes()).await.unwrap();
        self.writer.write_all(b"\n").await.unwrap();
    }
    async fn send(&mut self, v: Value) {
        self.send_raw(&v.to_string()).await;
    }
    async fn recv(&mut self) -> Value {
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(5), self.reader.read_line(&mut line))
            .await
            .expect("timed out waiting for a message")
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }
    async fn recv_within(&mut self, d: Duration) -> Option<Value> {
        let mut line = String::new();
        match tokio::time::timeout(d, self.reader.read_line(&mut line)).await {
            Ok(Ok(n)) if n > 0 => Some(serde_json::from_str(&line).unwrap()),
            _ => None,
        }
    }
}

fn start(
    max: usize,
) -> (
    Client,
    mpsc::UnboundedReceiver<(u64, String)>,
    tokio::task::JoinHandle<()>,
) {
    let (a, b) = UnixStream::pair().unwrap();
    let (tx, rx) = mpsc::unbounded_channel();
    let handler = Arc::new(TestHandler { notes: tx });
    let opts = ServeOptions {
        max_message_bytes: max,
        exit_when_idle: true,
    };
    let (r, w) = a.into_split();
    let task = tokio::spawn(async move { serve_connection(r, w, handler, opts).await });
    (Client::new(b), rx, task)
}

#[tokio::test]
async fn request_response_and_ping() {
    let (mut c, _n, _t) = start(1 << 20);
    c.send(json!({"jsonrpc":"2.0","id":1,"method":"echo","params":{"x":1}}))
        .await;
    assert_eq!(
        c.recv().await,
        json!({"jsonrpc":"2.0","id":1,"result":{"x":1}})
    );
    c.send(json!({"jsonrpc":"2.0","id":"p","method":"ping"}))
        .await;
    assert_eq!(
        c.recv().await,
        json!({"jsonrpc":"2.0","id":"p","result":{}})
    );
    c.send(json!({"jsonrpc":"2.0","id":2,"method":"nope"}))
        .await;
    assert_eq!(c.recv().await["error"]["code"], -32601);
}

#[tokio::test]
async fn malformed_input_keeps_the_session_open() {
    let (mut c, _n, _t) = start(1 << 20);
    c.send_raw("{not json").await;
    let e = c.recv().await;
    assert_eq!(e["id"], Value::Null);
    assert_eq!(e["error"]["code"], -32700);
    c.send_raw("[1,2]").await;
    assert_eq!(c.recv().await["error"]["code"], -32600);
    c.send(json!({"jsonrpc":"2.0","id":3,"method":"echo","params":"still here"}))
        .await;
    assert_eq!(c.recv().await["result"], "still here");
}

#[tokio::test]
async fn oversized_message_is_refused_and_session_continues() {
    let (mut c, _n, _t) = start(64);
    let big = json!({"jsonrpc":"2.0","id":1,"method":"echo","params":"x".repeat(200)});
    c.send(big).await;
    let e = c.recv().await;
    assert_eq!(e["id"], Value::Null);
    assert_eq!(e["error"]["code"], -32600);
    c.send(json!({"jsonrpc":"2.0","id":2,"method":"echo","params":1}))
        .await;
    assert_eq!(c.recv().await["result"], 1);
}

#[tokio::test]
async fn sampling_carries_the_related_request_id() {
    let (mut c, _n, _t) = start(1 << 20);
    c.send(json!({"jsonrpc":"2.0","id":"r1","method":"sample"}))
        .await;
    let req = c.recv().await;
    assert_eq!(req["method"], "sampling/createMessage");
    assert_eq!(req["params"]["_meta"]["dev.kbi/relatedRequestId"], "r1");
    assert_eq!(req["params"]["messages"], json!([]));
    c.send(json!({"jsonrpc":"2.0","id":req["id"],"result":{"content":"ok"}}))
        .await;
    assert_eq!(
        c.recv().await,
        json!({"jsonrpc":"2.0","id":"r1","result":{"content":"ok"}})
    );
}

#[tokio::test]
async fn other_requests_carry_no_related_id() {
    let (mut c, _n, _t) = start(1 << 20);
    c.send(json!({"jsonrpc":"2.0","id":7,"method":"plain"}))
        .await;
    let req = c.recv().await;
    assert_eq!(req["method"], "roots/list");
    assert!(req["params"].get("_meta").is_none());
    c.send(json!({"jsonrpc":"2.0","id":req["id"],"error":{"code":-1,"message":"no"}}))
        .await;
    assert_eq!(c.recv().await["error"]["message"], "no");
}

#[tokio::test]
async fn cancellation_aborts_without_a_response() {
    let (mut c, mut notes, _t) = start(1 << 20);
    c.send(json!({"jsonrpc":"2.0","id":5,"method":"slow"}))
        .await;
    c.send(json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":5}}))
        .await;
    c.send(json!({"jsonrpc":"2.0","id":6,"method":"echo","params":"after"}))
        .await;
    let r = c.recv().await;
    assert_eq!(r["id"], 6);
    assert!(
        c.recv_within(Duration::from_millis(200)).await.is_none(),
        "cancelled request must not answer"
    );
    let (_, m) = notes.recv().await.unwrap();
    assert_eq!(m, "notifications/cancelled");
}

#[tokio::test]
async fn session_ends_when_the_client_disconnects() {
    let (mut c, _n, task) = start(1 << 20);
    c.send(json!({"jsonrpc":"2.0","id":1,"method":"slow"}))
        .await;
    drop(c);
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("session did not end")
        .unwrap();
}

#[tokio::test]
async fn serve_runs_independent_sessions_and_exits_when_idle() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mcp.sock");
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    let (tx, _rx) = mpsc::unbounded_channel();
    let server = tokio::spawn(serve(
        listener,
        Arc::new(TestHandler { notes: tx }),
        ServeOptions::default(),
    ));

    let mut a = Client::new(UnixStream::connect(&path).await.unwrap());
    let mut b = Client::new(UnixStream::connect(&path).await.unwrap());
    a.send(json!({"jsonrpc":"2.0","id":1,"method":"whoami"}))
        .await;
    b.send(json!({"jsonrpc":"2.0","id":1,"method":"whoami"}))
        .await;
    let ida = a.recv().await["result"].clone();
    let idb = b.recv().await["result"].clone();
    assert_ne!(ida, idb, "each connection is its own session");

    drop(a);
    drop(b);
    let result = tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .expect("serve did not exit");
    result.unwrap().unwrap();
}
