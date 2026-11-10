//! Phase 1 end to end, in process: an MCP client speaks through the
//! `kbi connect` relay to the real kernel driver, which routes to a server
//! built on `kbi-server`, all on sockets under a temporary run directory.
//!
//! The test runs as the kernel's own UID, which has full access
//! (ADR-0018 d16). Its account's core-fs is the fake server.

use std::sync::Arc;
use std::time::Duration;

use kbi_cli::connect::relay;
use kbi_kernel::driver::{self, startup, DriverConfig};
use kbi_kernel::permissions::peercred;
use kbi_kernel::router::RouterSettings;
use kbi_server::{Handler, RequestContext, RpcError, ServeOptions};
use serde_json::{json, Value};
use tokio::io::{duplex, AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines};
use tokio::net::{UnixListener, UnixStream};

/// A small core-fs: tools and resources.
struct FakeCoreFs;

impl Handler for FakeCoreFs {
    async fn handle_request(
        &self,
        _ctx: RequestContext,
        method: String,
        params: Value,
    ) -> Result<Value, RpcError> {
        match method.as_str() {
            "initialize" => Ok(json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {"tools": {}, "resources": {}},
                "serverInfo": {"name": "core-fs", "version": "0"},
                "instructions": "Paths are relative to your home directory."
            })),
            "tools/list" => Ok(json!({"tools": [
                {"name": "read_file", "description": "Read a file.", "inputSchema": {"type": "object"}},
                {"name": "grep", "inputSchema": {"type": "object"}}
            ]})),
            "tools/call" => {
                let path = params["arguments"]["path"].as_str().unwrap_or("?");
                Ok(json!({"content": [
                    {"type": "text", "text": format!("contents of {path}")},
                    {"type": "resource_link", "uri": format!("file://{path}"), "name": path}
                ]}))
            }
            "resources/read" => Ok(json!({"contents": [
                {"uri": params["uri"], "text": "hello"}
            ]})),
            other => Err(RpcError::method_not_found(other)),
        }
    }
}

struct Client {
    to_bridge: DuplexStream,
    from_bridge: Lines<BufReader<DuplexStream>>,
    next: i64,
}

impl Client {
    async fn notify(&mut self, method: &str) {
        let m = json!({"jsonrpc": "2.0", "method": method});
        self.to_bridge
            .write_all(format!("{m}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let m = json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params});
        self.to_bridge
            .write_all(format!("{m}\n").as_bytes())
            .await
            .unwrap();
        let line = tokio::time::timeout(Duration::from_secs(5), self.from_bridge.next_line())
            .await
            .expect("a reply within 5 s")
            .unwrap()
            .expect("bridge open");
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], self.next);
        reply
    }
}

#[tokio::test]
async fn a_client_reaches_a_server_through_kbi_connect_and_the_kernel() {
    let dir = tempfile::tempdir().unwrap();
    let uid = unsafe { libc::getuid() };
    let (user, _) = peercred::lookup_user(uid).expect("the test user has a passwd entry");

    // The account's core-fs, at its per-agent socket (ADR-0011).
    let agent_dir = dir.path().join("agents").join(&user);
    std::fs::create_dir_all(&agent_dir).unwrap();
    let core_fs = UnixListener::bind(agent_dir.join("core-fs.sock")).unwrap();
    let opts = ServeOptions {
        exit_when_idle: false,
        ..ServeOptions::default()
    };
    tokio::spawn(kbi_server::serve(core_fs, Arc::new(FakeCoreFs), opts));

    // The kernel.
    let kernel_sock = dir.path().join("kernel.sock");
    let listener = UnixListener::bind(&kernel_sock).unwrap();
    let config = DriverConfig {
        settings: RouterSettings::default(),
        run_dir: dir.path().to_path_buf(),
        max_message_bytes: 1 << 20,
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

    // The client, speaking through the bridge.
    let (to_bridge, bridge_in) = duplex(4096);
    let (bridge_out, from_bridge) = duplex(4096);
    let bridge = tokio::spawn(relay(
        UnixStream::connect(&kernel_sock).await.unwrap(),
        bridge_in,
        bridge_out,
    ));
    let mut client = Client {
        to_bridge,
        from_bridge: BufReader::new(from_bridge).lines(),
        next: 0,
    };

    let init = client
        .call(
            "initialize",
            json!({"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "test"}}),
        )
        .await;
    let caps = &init["result"]["capabilities"];
    assert!(caps["tools"].is_object() && caps["resources"]["subscribe"] == true);
    // Root-equivalent access: the system servers are namespaces.
    let instructions = init["result"]["instructions"].as_str().unwrap();
    assert!(instructions.contains("- registry: \""));
    client.notify("notifications/initialized").await;

    // Tier 1: core-fs tools straight from the live listing.
    let list = client.call("tools/list", json!({})).await;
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
            "core-fs__grep",
            "list_namespace_tools",
            "read_skill"
        ]
    );

    // A call is routed with the original name, and the result's resource
    // link comes back as a kbi:// URI.
    let called = client
        .call(
            "tools/call",
            json!({"name": "core-fs__read_file", "arguments": {"path": "/notes.md"}}),
        )
        .await;
    let content = &called["result"]["content"];
    assert_eq!(content[0]["text"], "contents of /notes.md");
    assert_eq!(content[1]["uri"], "kbi://core-fs/file:///notes.md");
    assert_eq!(
        content[1]["_meta"]["dev.kbi/originalUri"],
        "file:///notes.md"
    );

    // Reading that URI back reaches the same server with its own URI.
    let read = client
        .call("resources/read", json!({"uri": content[1]["uri"]}))
        .await;
    assert_eq!(read["result"]["contents"][0]["text"], "hello");
    assert_eq!(
        read["result"]["contents"][0]["uri"],
        "kbi://core-fs/file:///notes.md"
    );

    // The meta-tool returns the server's own instructions on demand.
    let ns = client
        .call(
            "tools/call",
            json!({"name": "list_namespace_tools", "arguments": {"namespace": "core-fs"}}),
        )
        .await;
    assert_eq!(
        ns["result"]["structuredContent"]["instructions"],
        "Paths are relative to your home directory."
    );

    // The client goes away: the bridge ends cleanly.
    drop(client);
    tokio::time::timeout(Duration::from_secs(5), bridge)
        .await
        .expect("the bridge ends")
        .unwrap()
        .unwrap();
    let _ = stop.send(());
    kernel.await.unwrap().unwrap();
}

/// The real core-fs, behind the real kernel, through the bridge.
#[tokio::test]
async fn the_real_core_fs_through_kbi_connect() {
    let dir = tempfile::tempdir().unwrap();
    let uid = unsafe { libc::getuid() };
    let (user, _) = peercred::lookup_user(uid).unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("hello.txt"), "hi from core-fs").unwrap();

    let agent_dir = dir.path().join("agents").join(&user);
    std::fs::create_dir_all(&agent_dir).unwrap();
    let core_fs = UnixListener::bind(agent_dir.join("core-fs.sock")).unwrap();
    let opts = ServeOptions {
        exit_when_idle: false,
        ..ServeOptions::default()
    };
    tokio::spawn(kbi_server::serve(
        core_fs,
        Arc::new(kbi_core_fs::CoreFs::new(&home)),
        opts,
    ));

    let kernel_sock = dir.path().join("kernel.sock");
    let config = DriverConfig {
        settings: RouterSettings::default(),
        run_dir: dir.path().to_path_buf(),
        max_message_bytes: 1 << 20,
        writer_queue: 64,
        kernel_uid: uid,
        listing_cache: dir.path().join("listings"),
        unit_diagnosis: false,
        catalog: startup::shipped_catalog(),
        tiers: startup::load_tiers(&dir.path().join("no-tiers.yaml")),
    };
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let kernel = tokio::spawn(driver::run(
        UnixListener::bind(&kernel_sock).unwrap(),
        config,
        async {
            let _ = stopped.await;
        },
    ));

    let (to_bridge, bridge_in) = duplex(1 << 16);
    let (bridge_out, from_bridge) = duplex(1 << 16);
    let bridge = tokio::spawn(relay(
        UnixStream::connect(&kernel_sock).await.unwrap(),
        bridge_in,
        bridge_out,
    ));
    let mut client = Client {
        to_bridge,
        from_bridge: BufReader::new(from_bridge).lines(),
        next: 0,
    };
    client
        .call(
            "initialize",
            json!({"protocolVersion": "2025-11-25", "capabilities": {}}),
        )
        .await;
    client.notify("notifications/initialized").await;

    let list = client.call("tools/list", json!({})).await;
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    // Tier 1 is core-fs's read tools that exist; the gated ones arrive in Phase 5.
    assert_eq!(
        names,
        [
            "core-fs__read_file",
            "core-fs__list_directory",
            "list_namespace_tools",
            "read_skill"
        ]
    );

    let read = client
        .call(
            "tools/call",
            json!({"name": "core-fs__read_file", "arguments": {"path": "hello.txt"}}),
        )
        .await;
    assert_eq!(read["result"]["content"][0]["text"], "hi from core-fs");

    let skill = client
        .call(
            "tools/call",
            json!({"name": "read_skill", "arguments": {"namespace": "core-fs"}}),
        )
        .await;
    let guide = skill["result"]["content"][0]["text"].as_str().unwrap();
    assert!(guide.starts_with("# core-fs"));
    assert!(guide.contains("Instructions from the core-fs server"));

    drop(client);
    bridge.await.unwrap().unwrap();
    let _ = stop.send(());
    kernel.await.unwrap().unwrap();
}
