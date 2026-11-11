//! kbi-apply's request loop over real sockets in a temporary directory. The
//! test runs as an ordinary user, so the UID treated as root is the test's
//! own (Phase 4 plan, design decision 8).

use std::time::Duration;

use std::path::Path;
use std::sync::{Arc, Mutex};

use kbi_apply::outputs::{FileSpec, Outputs, RecordKey, Systemd};
use kbi_apply::peer::PeerRules;
use kbi_apply::{serve_with, ApplyConfig, NoRenderers, Render};
use kbi_apply_protocol::{call, read_frame, Reply, MAX_MESSAGE};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::net::{UnixListener, UnixStream};

struct Running {
    dir: tempfile::TempDir,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl Running {
    fn units(&self) -> std::path::PathBuf {
        self.dir.path().join("units.sock")
    }
    fn admin(&self) -> std::path::PathBuf {
        self.dir.path().join("admin.sock")
    }
    fn audit(&self) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join("audit/apply.log"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}

fn start(rules: PeerRules, idle_exit: Option<Duration>) -> Running {
    start_with(rules, idle_exit, Box::new(NoRenderers), None)
}

/// The systemd stand-in: counts reloads.
#[derive(Clone, Default)]
struct Reloads(Arc<Mutex<u32>>);

impl Systemd for Reloads {
    fn daemon_reload(&mut self) -> Result<(), String> {
        *self.0.lock().unwrap() += 1;
        Ok(())
    }
}

fn start_with(
    rules: PeerRules,
    idle_exit: Option<Duration>,
    render: Box<dyn Render>,
    seed: Option<&dyn Fn(&Path)>,
) -> Running {
    let dir = tempfile::tempdir().unwrap();
    if let Some(seed) = seed {
        seed(dir.path());
    }
    let units = UnixListener::bind(dir.path().join("units.sock")).unwrap();
    let admin = UnixListener::bind(dir.path().join("admin.sock")).unwrap();
    let config = ApplyConfig {
        state_dir: dir.path().join("state"),
        audit_log: dir.path().join("audit/apply.log"),
        output_roots: vec![dir.path().join("units")],
        approvals_dir: dir.path().join("approvals"),
        packages_dir: dir.path().join("packages"),
        rules,
        idle_exit,
        read_timeout: Duration::from_secs(5),
    };
    let task = tokio::spawn(serve_with(
        Some(units),
        Some(admin),
        config,
        Box::new(Reloads::default()),
        render,
    ));
    Running { dir, task }
}

fn us() -> PeerRules {
    PeerRules {
        admin_uid: unsafe { libc::getuid() },
        units_gid: Some(unsafe { libc::getgid() }),
    }
}

async fn raw_reply(stream: &mut UnixStream) -> Reply {
    let body = read_frame(stream).await.unwrap().expect("a reply");
    serde_json::from_slice(&body).unwrap()
}

#[tokio::test]
async fn requests_are_checked_answered_and_audited() {
    let k = start(us(), None);

    // An allowed type on its socket reaches the handler.
    let r = call(&k.admin(), &json!({"type":"apply-agent","user":"alice"}))
        .await
        .unwrap();
    assert!(!r.accepted);
    assert_eq!(
        r.reasons,
        ["apply-agent requests are not available in this build yet"]
    );

    // The wrong socket, an unknown type, a control character.
    let r = call(&k.admin(), &json!({"type":"unit","server":"x"}))
        .await
        .unwrap();
    assert_eq!(r.reasons, ["unit requests are not accepted on this socket"]);
    let r = call(&k.units(), &json!({"type":"remove-agent","user":"alice"}))
        .await
        .unwrap();
    assert_eq!(
        r.reasons,
        ["remove-agent requests are not accepted on this socket"]
    );
    let r = call(&k.units(), &json!({"type":"format-disk"}))
        .await
        .unwrap();
    assert_eq!(r.reasons, ["unknown request type \"format-disk\""]);
    let r = call(&k.admin(), &json!({"type":"apply-agent","user":"ali\nce"}))
        .await
        .unwrap();
    assert_eq!(r.reasons, ["control character in a string at $.user"]);

    let audit = k.audit();
    assert_eq!(audit.len(), 5, "every request is recorded");
    assert_eq!(audit[0]["channel"], "admin");
    assert_eq!(
        audit[0]["request"],
        json!({"type":"apply-agent","user":"alice"})
    );
    assert_eq!(audit[0]["accepted"], false);
    assert_eq!(
        audit[1]["reasons"][0],
        "unit requests are not accepted on this socket"
    );
    assert_eq!(
        audit[4]["request"]["unparsed"],
        "{\"type\":\"apply-agent\",\"user\":\"ali\\nce\"}"
    );
    assert!(audit[0]["time"].as_str().unwrap().ends_with('Z'));
    k.task.abort();
}

#[tokio::test]
async fn several_requests_share_a_connection_and_an_oversized_one_ends_it() {
    let k = start(us(), None);
    let mut s = UnixStream::connect(k.admin()).await.unwrap();
    for _ in 0..2 {
        let body = serde_json::to_vec(&json!({"type":"remove-agent","user":"alice"})).unwrap();
        s.write_all(&(body.len() as u32).to_be_bytes())
            .await
            .unwrap();
        s.write_all(&body).await.unwrap();
        assert!(!raw_reply(&mut s).await.accepted);
    }
    s.write_all(&((MAX_MESSAGE + 1) as u32).to_be_bytes())
        .await
        .unwrap();
    let r = raw_reply(&mut s).await;
    assert!(r.reasons[0].contains("exceeds"));
    assert!(
        read_frame(&mut s).await.unwrap().is_none(),
        "closed after an oversized message"
    );
    k.task.abort();
}

#[tokio::test]
async fn a_peer_the_socket_does_not_admit_is_refused_and_recorded() {
    let k = start(
        PeerRules {
            admin_uid: u32::MAX,
            units_gid: None,
        },
        None,
    );
    for socket in [k.admin(), k.units()] {
        let r = call(&socket, &json!({"type":"rerender"})).await.unwrap();
        assert!(!r.accepted);
        assert!(r.reasons[0].contains("may not use the"), "{:?}", r.reasons);
    }
    let audit = k.audit();
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[0]["request"], Value::Null);
    k.task.abort();
}

#[tokio::test]
async fn it_exits_when_idle() {
    let k = start(us(), Some(Duration::from_millis(200)));
    let r = call(&k.admin(), &json!({"type":"rerender"})).await.unwrap();
    assert!(r.accepted, "nothing stored: nothing to do");
    let done = tokio::time::timeout(Duration::from_secs(5), k.task).await;
    assert!(done.expect("exits when idle").unwrap().is_ok());
}

/// Renders a `unit` record into one file whose contents are the request's
/// `body`; refuses one whose `body` is "bad".
struct TestRenderer;

impl Render for TestRenderer {
    fn render(&self, kind: &str, request: &Value) -> Result<Vec<FileSpec>, Vec<String>> {
        let body = request["body"].as_str().unwrap_or_default();
        if kind != "unit" || body == "bad" {
            return Err(vec!["no longer passes the ring floor".into()]);
        }
        let name = request["server"].as_str().unwrap();
        let path = request["dir"].as_str().unwrap();
        Ok(vec![FileSpec::new(
            Path::new(path).join(format!("kbi-mcp-{name}.service")),
            format!("rendered {body}"),
            0o644,
        )])
    }
}

#[tokio::test]
async fn rerender_brings_records_up_to_date_and_leaves_failures_in_place() {
    let seed = |dir: &Path| {
        let units = dir.join("units");
        std::fs::create_dir(&units).unwrap();
        let mut out = Outputs::new(
            dir.join("state"),
            vec![units.clone()],
            Box::new(Reloads::default()),
        );
        for (server, body) in [("good", "v2"), ("broken", "bad")] {
            let key = RecordKey::new("unit", server).unwrap();
            let request =
                json!({"type":"unit","server":server,"body":body,"dir":units.to_str().unwrap()});
            let file = FileSpec::new(
                units.join(format!("kbi-mcp-{server}.service")),
                "old template",
                0o644,
            );
            out.apply(&key, &request, vec![file]).unwrap();
        }
    };
    let k = start_with(us(), None, Box::new(TestRenderer), Some(&seed));
    let r = call(&k.admin(), &json!({"type":"rerender"})).await.unwrap();
    assert!(r.accepted);
    let result = r.result.unwrap();
    assert_eq!(
        result["rerendered"],
        json!([{"record":"unit/good","changed":true}])
    );
    assert_eq!(result["failed"][0]["record"], "unit/broken");
    assert_eq!(
        result["failed"][0]["reasons"][0],
        "no longer passes the ring floor"
    );
    let units = k.dir.path().join("units");
    assert_eq!(
        std::fs::read_to_string(units.join("kbi-mcp-good.service")).unwrap(),
        "rendered v2"
    );
    assert_eq!(
        std::fs::read_to_string(units.join("kbi-mcp-broken.service")).unwrap(),
        "old template",
        "a request that no longer passes keeps its unit"
    );
    k.task.abort();
}

#[tokio::test]
async fn nothing_is_carried_out_while_the_audit_log_cannot_be_written() {
    let k = start(us(), None);
    // The log's directory becomes a file: nothing can be appended.
    std::fs::create_dir_all(k.dir.path()).unwrap();
    std::fs::write(k.dir.path().join("audit"), "not a directory").unwrap();
    let r = call(&k.admin(), &json!({"type":"rerender"})).await.unwrap();
    assert!(!r.accepted);
    assert!(
        r.reasons[0].contains("audit log cannot be written"),
        "{:?}",
        r.reasons
    );
    k.task.abort();
}

const DIGEST: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

const APPROVAL: &str = r#"
server: postgres
package: { version: 2.1.0, digest: sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa }
ring: 1
transport: socket
network: { mode: direct, destinations: ["127.0.0.1/32"], ports: [5432] }
limits: { memory: 1G, tasks: 64, cpu_quota: 50% }
instancing: shared
max_sessions: 4
"#;

#[tokio::test]
async fn unit_requests_are_checked_against_roots_approval() {
    let seed = |dir: &Path| {
        std::fs::create_dir_all(dir.join("approvals")).unwrap();
        std::fs::write(dir.join("approvals/postgres.yaml"), APPROVAL).unwrap();
        let bin = dir.join("packages/postgres").join(DIGEST).join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("server"), "#!/bin/sh\n").unwrap();
    };
    let k = start_with(us(), None, Box::new(NoRenderers), Some(&seed));
    let unit = json!({
        "type": "unit", "server": "postgres", "ring": 1,
        "package": {"version": "2.1.0", "digest": DIGEST},
        "transport": "socket", "entry": "bin/server",
        "network": {"mode": "direct", "ranges": ["127.0.0.1/32"], "ports": [5432]},
        "limits": {"memory": 536870912u64, "tasks": 32, "cpu": 25},
        "sessions": 4
    });
    let r = call(&k.units(), &unit).await.unwrap();
    assert!(
        r.reasons[0].contains("passes every check"),
        "{:?}",
        r.reasons
    );

    let mut wide = unit.clone();
    wide["sessions"] = json!(16);
    wide["network"]["ports"] = json!([5432, 22]);
    let r = call(&k.units(), &wide).await.unwrap();
    assert!(!r.accepted);
    assert_eq!(r.reasons.len(), 2, "{:?}", r.reasons);

    let mut unknown = unit.clone();
    unknown["server"] = json!("github");
    let r = call(&k.units(), &unknown).await.unwrap();
    assert!(
        r.reasons[0].contains("no usable approval record for github"),
        "{:?}",
        r.reasons
    );

    let mut traversal = unit.clone();
    traversal["server"] = json!("../../etc/passwd");
    let r = call(&k.units(), &traversal).await.unwrap();
    assert!(
        r.reasons[0].contains("server \"../../etc/passwd\""),
        "{:?}",
        r.reasons
    );
    k.task.abort();
}
