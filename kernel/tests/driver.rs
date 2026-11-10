//! The driver over real sockets: an agent connects to kernel.sock, and the
//! kernel routes to a fake core-fs listening at the per-agent socket path,
//! all under a temporary run directory.

use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixStream};

use kbi_kernel::driver::{self, startup, DriverConfig};
use kbi_kernel::permissions::peercred;
use kbi_kernel::router::RouterSettings;

const MAX: usize = 4096;

/// A minimal MCP server: answers initialize, tools/list and tools/call.
async fn fake_core_fs(listener: UnixListener) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        tokio::spawn(async move {
            let (r, mut w) = stream.into_split();
            let mut lines = BufReader::new(r).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let m: Value = serde_json::from_str(&line).unwrap();
                let Some(id) = m.get("id").cloned() else {
                    continue;
                };
                let result = match m["method"].as_str() {
                    Some("initialize") => json!({
                        "protocolVersion": "2025-11-25",
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "core-fs", "version": "0"}
                    }),
                    Some("tools/list") => json!({"tools": [
                        {"name": "read_file", "inputSchema": {"type": "object"}},
                        {"name": "write_file", "inputSchema": {"type": "object"}}
                    ]}),
                    Some("tools/call") => json!({"content": [
                        {"type": "text", "text": format!("called {}", m["params"]["name"])}
                    ]}),
                    _ => continue,
                };
                let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
                w.write_all(format!("{reply}\n").as_bytes()).await.unwrap();
            }
        });
    }
}

struct Client {
    lines: Lines<BufReader<OwnedReadHalf>>,
    w: OwnedWriteHalf,
}

impl Client {
    async fn connect(path: &Path) -> Client {
        let (r, w) = UnixStream::connect(path).await.unwrap().into_split();
        Client {
            lines: BufReader::new(r).lines(),
            w,
        }
    }

    async fn send_raw(&mut self, line: &str) {
        self.w.write_all(line.as_bytes()).await.unwrap();
        self.w.write_all(b"\n").await.unwrap();
    }

    async fn send(&mut self, v: Value) {
        self.send_raw(&v.to_string()).await;
    }

    async fn recv(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(5), self.lines.next_line())
            .await
            .expect("a reply within 5 s")
            .unwrap()
            .expect("connection open");
        serde_json::from_str(&line).unwrap()
    }
}

#[tokio::test]
async fn agent_to_core_fs_through_the_driver() {
    let dir = tempfile::tempdir().unwrap();
    let uid = unsafe { libc::getuid() };
    let (user, _) = peercred::lookup_user(uid).expect("the test user has a passwd entry");

    let agent_dir = dir.path().join("agents").join(&user);
    std::fs::create_dir_all(&agent_dir).unwrap();
    let core_fs = UnixListener::bind(agent_dir.join("core-fs.sock")).unwrap();
    tokio::spawn(fake_core_fs(core_fs));

    let kernel_sock = dir.path().join("kernel.sock");
    let listener = UnixListener::bind(&kernel_sock).unwrap();
    let config = DriverConfig {
        settings: RouterSettings::default(),
        run_dir: dir.path().to_path_buf(),
        max_message_bytes: MAX,
        writer_queue: 64,
        // The test runs as the kernel's own UID: full access (ADR-0018 d16).
        kernel_uid: uid,
        listing_cache: dir.path().join("listings"),
        unit_diagnosis: false,
        catalog: startup::shipped_catalog(),
        tiers: startup::load_tiers(&dir.path().join("no-tiers.yaml")),
    };
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let kernel = tokio::spawn(driver::run(listener, config, async {
        let _ = stopped.await;
    }));

    let mut c = Client::connect(&kernel_sock).await;
    c.send(json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{}}}))
        .await;
    let init = c.recv().await;
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    assert!(init["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains("KBI connects you"));
    c.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
        .await;

    c.send(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .await;
    let list = c.recv().await;
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "core-fs__read_file",
            "core-fs__write_file",
            "list_namespace_tools",
            "read_skill"
        ]
    );

    c.send(json!({"jsonrpc":"2.0","id":"call","method":"tools/call","params":{"name":"core-fs__read_file","arguments":{"path":"/x"}}}))
        .await;
    let called = c.recv().await;
    assert_eq!(called["id"], "call");
    assert_eq!(
        called["result"]["content"][0]["text"],
        "called \"read_file\""
    );

    // Malformed and oversized input is answered; the connection stays open.
    c.send_raw("{not json").await;
    assert_eq!(c.recv().await["error"]["code"], -32700);
    c.send_raw(&format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"ping\",\"pad\":\"{}\"}}",
        "x".repeat(MAX)
    ))
    .await;
    let big = c.recv().await;
    assert_eq!(big["error"]["code"], -32600);
    assert!(big["id"].is_null());
    c.send(json!({"jsonrpc":"2.0","id":2,"method":"ping"}))
        .await;
    assert_eq!(c.recv().await, json!({"jsonrpc":"2.0","id":2,"result":{}}));

    let _ = stop.send(());
    kernel.await.unwrap().unwrap();
}

#[tokio::test]
async fn an_unreachable_server_fails_only_that_request() {
    let dir = tempfile::tempdir().unwrap();
    let uid = unsafe { libc::getuid() };
    let kernel_sock = dir.path().join("kernel.sock");
    let listener = UnixListener::bind(&kernel_sock).unwrap();
    let config = DriverConfig {
        settings: RouterSettings::default(),
        run_dir: dir.path().to_path_buf(),
        max_message_bytes: MAX,
        writer_queue: 64,
        kernel_uid: uid,
        listing_cache: dir.path().join("listings"),
        unit_diagnosis: false,
        catalog: startup::shipped_catalog(),
        tiers: startup::load_tiers(&dir.path().join("no-tiers.yaml")),
    };
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let kernel = tokio::spawn(driver::run(listener, config, async {
        let _ = stopped.await;
    }));

    let mut c = Client::connect(&kernel_sock).await;
    c.send(json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{}}))
        .await;
    c.recv().await;
    // No policy socket exists under the run directory.
    c.send(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"policy__show_policy"}}))
        .await;
    let failed = c.recv().await;
    assert_eq!(failed["error"]["message"], "server policy is unavailable");
    assert!(failed["error"]["data"]
        .as_str()
        .unwrap()
        .contains("connect failed"));
    c.send(json!({"jsonrpc":"2.0","id":2,"method":"ping"}))
        .await;
    assert_eq!(c.recv().await["id"], 2);

    let _ = stop.send(());
    kernel.await.unwrap().unwrap();
}

fn config_in(dir: &Path, uid: u32) -> DriverConfig {
    DriverConfig {
        settings: RouterSettings::default(),
        run_dir: dir.to_path_buf(),
        max_message_bytes: MAX,
        writer_queue: 64,
        kernel_uid: uid,
        listing_cache: dir.join("listings"),
        unit_diagnosis: false,
        catalog: startup::shipped_catalog(),
        tiers: startup::load_tiers(&dir.join("no-tiers.yaml")),
    }
}

async fn list_tools(kernel_sock: &Path) -> Vec<String> {
    let mut c = Client::connect(kernel_sock).await;
    c.send(json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{}}))
        .await;
    c.recv().await;
    c.send(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .await;
    c.recv().await["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn listings_survive_a_restart_without_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let uid = unsafe { libc::getuid() };
    let (user, _) = peercred::lookup_user(uid).unwrap();
    let agent_dir = dir.path().join("agents").join(&user);
    std::fs::create_dir_all(&agent_dir).unwrap();
    let core_fs_sock = agent_dir.join("core-fs.sock");
    let server = tokio::spawn(fake_core_fs(UnixListener::bind(&core_fs_sock).unwrap()));
    let kernel_sock = dir.path().join("kernel.sock");

    // First run: listed live, and cached.
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let kernel = tokio::spawn(driver::run(
        UnixListener::bind(&kernel_sock).unwrap(),
        config_in(dir.path(), uid),
        async {
            let _ = stopped.await;
        },
    ));
    let live = list_tools(&kernel_sock).await;
    let _ = stop.send(());
    kernel.await.unwrap().unwrap();
    assert!(dir.path().join("listings/core-fs.json").exists());

    // The server goes away; the second run answers from the cache.
    server.abort();
    std::fs::remove_file(&core_fs_sock).unwrap();
    std::fs::remove_file(&kernel_sock).unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let kernel = tokio::spawn(driver::run(
        UnixListener::bind(&kernel_sock).unwrap(),
        config_in(dir.path(), uid),
        async {
            let _ = stopped.await;
        },
    ));
    let cached = list_tools(&kernel_sock).await;
    assert_eq!(cached, live);
    assert!(cached.contains(&"core-fs__read_file".to_string()));
    let _ = stop.send(());
    kernel.await.unwrap().unwrap();
}
