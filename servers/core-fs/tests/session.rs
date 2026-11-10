//! Core-fs over an MCP session, through `kbi-server`'s session code.

use std::sync::Arc;
use std::time::Duration;

use kbi_core_fs::{CoreFs, MAX_READ_BYTES, SKILL_URI};
use kbi_server::{serve_connection, ServeOptions};
use serde_json::{json, Value};
use tokio::io::{duplex, AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines};

struct Client {
    to: DuplexStream,
    from: Lines<BufReader<DuplexStream>>,
    next: i64,
}

impl Client {
    fn start(home: &std::path::Path) -> Client {
        let (to, server_in) = duplex(1 << 16);
        let (server_out, from) = duplex(1 << 22);
        let handler = Arc::new(CoreFs::new(home));
        tokio::spawn(serve_connection(
            server_in,
            server_out,
            handler,
            ServeOptions::default(),
        ));
        Client {
            to,
            from: BufReader::new(from).lines(),
            next: 0,
        }
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let m = json!({"jsonrpc":"2.0","id":self.next,"method":method,"params":params});
        self.to
            .write_all(format!("{m}\n").as_bytes())
            .await
            .unwrap();
        let line = tokio::time::timeout(Duration::from_secs(5), self.from.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }

    async fn tool(&mut self, name: &str, args: Value) -> Value {
        self.call("tools/call", json!({"name": name, "arguments": args}))
            .await["result"]
            .clone()
    }
}

fn text(result: &Value) -> &str {
    result["content"][0]["text"].as_str().unwrap()
}

#[tokio::test]
async fn handshake_and_listings() {
    let home = tempfile::tempdir().unwrap();
    let mut c = Client::start(home.path());
    let init = c
        .call(
            "initialize",
            json!({"protocolVersion":"2025-11-25","capabilities":{}}),
        )
        .await;
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    let tools = c.call("tools/list", json!({})).await;
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["read_file", "list_directory"]);
    let skill = c.call("resources/read", json!({"uri": SKILL_URI})).await;
    assert!(skill["result"]["contents"][0]["text"]
        .as_str()
        .unwrap()
        .starts_with("# core-fs"));
    let missing = c
        .call("resources/read", json!({"uri": "skill://other/SKILL.md"}))
        .await;
    assert_eq!(missing["error"]["code"], -32002);
    let unknown = c.call("tools/call", json!({"name": "write_file"})).await;
    assert_eq!(unknown["error"]["code"], -32602);
}

#[tokio::test]
async fn read_file_resolves_paths_and_refuses_what_it_cannot_return() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    std::fs::create_dir(h.join("notes")).unwrap();
    std::fs::write(h.join("notes/a.md"), "hello").unwrap();
    std::fs::write(h.join("binary"), [0xff, 0xfe, 0x00]).unwrap();
    std::fs::write(h.join("big"), vec![b'x'; MAX_READ_BYTES as usize + 1]).unwrap();
    let mut c = Client::start(h);

    for path in ["notes/a.md", "~/notes/a.md"] {
        let r = c.tool("read_file", json!({"path": path})).await;
        assert_eq!(text(&r), "hello", "{path}");
        assert!(r.get("isError").is_none());
    }
    let abs = h.join("notes/a.md").display().to_string();
    assert_eq!(
        text(&c.tool("read_file", json!({"path": abs})).await),
        "hello"
    );

    for (path, needle) in [
        ("nope.md", "No such file"),
        ("notes", "is a directory"),
        ("binary", "not UTF-8"),
        ("big", "up to 1048576 bytes"),
        ("", "needs a path"),
    ] {
        let r = c.tool("read_file", json!({"path": path})).await;
        assert_eq!(r["isError"], true, "{path}");
        assert!(text(&r).contains(needle), "{path}: {}", text(&r));
    }
}

#[tokio::test]
async fn list_directory_reports_types_sorted() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    std::fs::create_dir(h.join("b-dir")).unwrap();
    std::fs::write(h.join("a.txt"), "12345").unwrap();
    std::os::unix::fs::symlink("a.txt", h.join("c-link")).unwrap();
    let mut c = Client::start(h);

    let r = c.tool("list_directory", json!({})).await;
    assert_eq!(text(&r), "a.txt (5 bytes)\nb-dir/\nc-link@");
    assert_eq!(
        r["structuredContent"]["entries"],
        json!([
            {"name": "a.txt", "type": "file", "size": 5},
            {"name": "b-dir", "type": "dir"},
            {"name": "c-link", "type": "symlink"}
        ])
    );
    let missing = c.tool("list_directory", json!({"path": "none"})).await;
    assert_eq!(missing["isError"], true);
}
