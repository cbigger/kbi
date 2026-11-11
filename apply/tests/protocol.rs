//! kbi-apply's request loop over real sockets in a temporary directory. The
//! test runs as an ordinary user, so the UID treated as root is the test's
//! own (Phase 4 plan, design decision 8).

use std::time::Duration;

use kbi_apply::peer::PeerRules;
use kbi_apply::{serve, ApplyConfig};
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
    let dir = tempfile::tempdir().unwrap();
    let units = UnixListener::bind(dir.path().join("units.sock")).unwrap();
    let admin = UnixListener::bind(dir.path().join("admin.sock")).unwrap();
    let config = ApplyConfig {
        state_dir: dir.path().join("state"),
        audit_log: dir.path().join("audit/apply.log"),
        rules,
        idle_exit,
        read_timeout: Duration::from_secs(5),
    };
    let task = tokio::spawn(serve(Some(units), Some(admin), config));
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
        let body = serde_json::to_vec(&json!({"type":"rerender"})).unwrap();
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
    assert!(!r.accepted);
    let done = tokio::time::timeout(Duration::from_secs(5), k.task).await;
    assert!(done.expect("exits when idle").unwrap().is_ok());
}
