//! kbi-apply's request loop over real sockets in a temporary directory. The
//! test runs as an ordinary user, so the UID treated as root is the test's
//! own (Phase 4 plan, design decision 8).

use std::time::Duration;

use std::path::Path;
use std::sync::{Arc, Mutex};

use kbi_apply::outputs::{FileSpec, Outputs, RecordKey, Systemd};
use kbi_apply::peer::PeerRules;
use kbi_apply::{serve_with, ApplyConfig, Layout, NoRenderers, Render, Renderer, Verify};
use kbi_apply_protocol::{call, call_with_fd, read_frame, Reply, MAX_MESSAGE};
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

/// The verifier stand-in: records the unit files it is shown, and refuses
/// them all while `refuse` is set.
#[derive(Clone, Default)]
struct Verifier {
    seen: Arc<Mutex<Vec<String>>>,
    refuse: Arc<Mutex<bool>>,
}

impl Verify for Verifier {
    fn verify(&self, units: &[FileSpec]) -> Result<(), Vec<String>> {
        self.seen.lock().unwrap().extend(
            units
                .iter()
                .map(|u| u.path.file_name().unwrap().to_string_lossy().into_owned()),
        );
        if *self.refuse.lock().unwrap() {
            return Err(vec!["systemd-analyze verify: refused by the test".into()]);
        }
        Ok(())
    }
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
    start_full(rules, idle_exit, render, seed, Verifier::default())
}

/// The test layout: everything under the temporary directory, and the
/// kernel group taken to be the test's own group.
fn layout(dir: &Path) -> Layout {
    let mut layout = Layout::under(dir);
    layout.kernel_gid = Some(unsafe { libc::getgid() });
    layout
}

fn start_full(
    rules: PeerRules,
    idle_exit: Option<Duration>,
    render: Box<dyn Render>,
    seed: Option<&dyn Fn(&Path)>,
    verify: Verifier,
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
        layout: layout(dir.path()),
        rules,
        idle_exit,
        read_timeout: Duration::from_secs(5),
        packages: Default::default(),
    };
    let task = tokio::spawn(serve_with(
        Some(units),
        Some(admin),
        config,
        Box::new(Reloads::default()),
        render,
        Box::new(verify),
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
sampling: { enabled: true, tools: { analyze: { max_tokens: 2000, max_rounds: 3 } } }
instancing: shared
max_sessions: 4
"#;

/// An approval record for postgres, and its installed package.
fn seed_postgres(dir: &Path) {
    std::fs::create_dir_all(dir.join("approvals")).unwrap();
    std::fs::write(dir.join("approvals/postgres.yaml"), APPROVAL).unwrap();
    let bin = layout(dir).package_dir("postgres", DIGEST).join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("server"), "#!/bin/sh\n").unwrap();
}

fn postgres_unit() -> Value {
    json!({
        "type": "unit", "server": "postgres", "ring": 1,
        "package": {"version": "2.1.0", "digest": DIGEST},
        "transport": "socket", "entry": "bin/server",
        "network": {"mode": "direct", "ranges": ["127.0.0.1/32"], "ports": [5432]},
        "limits": {"memory": 536870912u64, "tasks": 32, "cpu": 25},
        "sessions": 4
    })
}

/// The real renderer, over the running instance's own temporary layout.
fn start_rendering(verify: Verifier) -> Running {
    // The renderer needs the temporary directory's path, known only once it
    // exists, so it is created first and seeded in place.
    let dir = tempfile::tempdir().unwrap();
    seed_postgres(dir.path());
    let units = UnixListener::bind(dir.path().join("units.sock")).unwrap();
    let admin = UnixListener::bind(dir.path().join("admin.sock")).unwrap();
    let config = ApplyConfig {
        state_dir: dir.path().join("state"),
        audit_log: dir.path().join("audit/apply.log"),
        layout: layout(dir.path()),
        rules: us(),
        idle_exit: None,
        read_timeout: Duration::from_secs(5),
        packages: Default::default(),
    };
    let render = Box::new(Renderer::new(config.layout.clone()));
    let task = tokio::spawn(serve_with(
        Some(units),
        Some(admin),
        config,
        Box::new(Reloads::default()),
        render,
        Box::new(verify),
    ));
    Running { dir, task }
}

#[tokio::test]
async fn unit_requests_are_checked_rendered_verified_and_written() {
    let verify = Verifier::default();
    let k = start_rendering(verify.clone());
    let r = call(&k.units(), &postgres_unit()).await.unwrap();
    assert!(r.accepted, "{:?}", r.reasons);
    let result = r.result.unwrap();
    assert_eq!(result["record"], "unit/postgres");
    let units = k.dir.path().join("units");
    let written: Vec<String> = result["written"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        written,
        [
            units.join("kbi-mcp-postgres.socket").display().to_string(),
            units.join("kbi-mcp-postgres.service").display().to_string()
        ]
    );
    assert_eq!(
        *verify.seen.lock().unwrap(),
        ["kbi-mcp-postgres.socket", "kbi-mcp-postgres.service"],
        "both units are verified before they are written"
    );
    let service = std::fs::read_to_string(units.join("kbi-mcp-postgres.service")).unwrap();
    let entry = layout(k.dir.path())
        .package_dir("postgres", DIGEST)
        .join("bin/server");
    assert!(
        service.contains(&format!("ExecStart=\"{}\"\n", entry.display())),
        "{service}"
    );
    assert!(service.contains("IPAddressAllow=127.0.0.1/32\n"));

    // The same request again changes nothing.
    let r = call(&k.units(), &postgres_unit()).await.unwrap();
    assert!(r.accepted);
    assert_eq!(r.result.unwrap()["written"], json!([]));

    let audit = k.audit();
    assert_eq!(audit[0]["accepted"], true);
    assert_eq!(audit[0]["request"], postgres_unit());
    k.task.abort();
}

#[tokio::test]
async fn requests_beyond_the_approval_are_rejected_before_rendering() {
    let k = start_rendering(Verifier::default());
    let mut wide = postgres_unit();
    wide["sessions"] = json!(16);
    wide["network"]["ports"] = json!([5432, 22]);
    let r = call(&k.units(), &wide).await.unwrap();
    assert!(!r.accepted);
    assert_eq!(r.reasons.len(), 2, "{:?}", r.reasons);

    let mut unknown = postgres_unit();
    unknown["server"] = json!("github");
    let r = call(&k.units(), &unknown).await.unwrap();
    assert!(
        r.reasons[0].contains("no usable approval record for github"),
        "{:?}",
        r.reasons
    );

    let mut traversal = postgres_unit();
    traversal["server"] = json!("../../etc/passwd");
    let r = call(&k.units(), &traversal).await.unwrap();
    assert!(
        r.reasons[0].contains("server \"../../etc/passwd\""),
        "{:?}",
        r.reasons
    );
    assert!(
        !k.dir.path().join("units").exists(),
        "nothing is written for a rejected request"
    );
    k.task.abort();
}

#[tokio::test]
async fn a_unit_that_fails_verification_is_not_installed() {
    let verify = Verifier::default();
    *verify.refuse.lock().unwrap() = true;
    let k = start_rendering(verify);
    let r = call(&k.units(), &postgres_unit()).await.unwrap();
    assert!(!r.accepted);
    assert_eq!(r.reasons, ["systemd-analyze verify: refused by the test"]);
    assert!(!k.dir.path().join("units").exists());
    assert!(!k
        .dir
        .path()
        .join("state/records/unit/postgres.json")
        .exists());
    k.task.abort();
}

#[tokio::test]
async fn profiles_are_written_for_the_kernel_group() {
    use std::os::unix::fs::MetadataExt;
    let verify = Verifier::default();
    let k = start_rendering(verify.clone());
    let profile = json!({
        "type": "profile", "server": "postgres", "ring": 1, "sampling_enabled": true,
        "tools_with_sampling": {"analyze": {"purpose": "Interpret query results", "max_tokens": 2000, "max_rounds": 3}},
        "elicitation_enabled": false
    });
    let r = call(&k.units(), &profile).await.unwrap();
    assert!(r.accepted, "{:?}", r.reasons);
    let path = k.dir.path().join("sampling/postgres.json");
    let meta = std::fs::metadata(&path).unwrap();
    assert_eq!(meta.mode() & 0o777, 0o640);
    assert_eq!(meta.gid(), unsafe { libc::getgid() });
    let written: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let mut expected = profile.clone();
    expected.as_object_mut().unwrap().remove("type");
    assert_eq!(written, expected);
    assert!(
        verify.seen.lock().unwrap().is_empty(),
        "a profile has no units to verify"
    );
    k.task.abort();
}

#[tokio::test]
async fn rerender_checks_stored_requests_against_the_current_approval() {
    let k = start_rendering(Verifier::default());
    assert!(call(&k.units(), &postgres_unit()).await.unwrap().accepted);
    let service = k.dir.path().join("units/kbi-mcp-postgres.service");
    let before = std::fs::read_to_string(&service).unwrap();

    // Root narrows the approval below what was installed.
    std::fs::write(
        k.dir.path().join("approvals/postgres.yaml"),
        APPROVAL.replace("max_sessions: 4", "max_sessions: 2"),
    )
    .unwrap();
    let r = call(&k.admin(), &json!({"type":"rerender"})).await.unwrap();
    assert!(r.accepted);
    let result = r.result.unwrap();
    assert_eq!(result["rerendered"], json!([]));
    assert_eq!(result["failed"][0]["record"], "unit/postgres");
    assert_eq!(
        result["failed"][0]["reasons"][0],
        "sessions 4 exceeds the approved 2"
    );
    assert_eq!(
        std::fs::read_to_string(&service).unwrap(),
        before,
        "a request that no longer passes keeps its units"
    );

    // Restored, it re-renders with nothing to change.
    std::fs::write(k.dir.path().join("approvals/postgres.yaml"), APPROVAL).unwrap();
    let r = call(&k.admin(), &json!({"type":"rerender"})).await.unwrap();
    assert_eq!(
        r.result.unwrap()["rerendered"],
        json!([{"record":"unit/postgres","changed":false}])
    );
    k.task.abort();
}

/// A small valid archive: one file, in POSIX ustar form.
fn tiny_archive() -> Vec<u8> {
    let mut h = [0u8; 512];
    h[..5].copy_from_slice(b"hello");
    h[100..108].copy_from_slice(b"0000644\0");
    h[108..116].copy_from_slice(b"0000000\0");
    h[116..124].copy_from_slice(b"0000000\0");
    h[124..136].copy_from_slice(b"00000000003\0");
    h[136..148].copy_from_slice(b"00000000000\0");
    h[156] = b'0';
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[148..156].fill(b' ');
    let sum: u32 = h.iter().map(|&c| u32::from(c)).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    let mut v = h.to_vec();
    let mut data = b"hi\n".to_vec();
    data.resize(512, 0);
    v.extend(data);
    v.extend([0u8; 1024]);
    v
}

fn archive_fd(bytes: &[u8]) -> std::fs::File {
    use std::io::{Seek, Write};
    let mut f = tempfile::tempfile().unwrap();
    f.write_all(bytes).unwrap();
    f.rewind().unwrap();
    f
}

#[tokio::test]
async fn packages_are_staged_over_the_admin_socket_and_audited_with_their_digest() {
    use std::os::unix::io::AsFd;
    let k = start(us(), None);
    let file = archive_fd(&tiny_archive());
    let r = call_with_fd(&k.admin(), &json!({"type":"stage-package"}), file.as_fd())
        .await
        .unwrap();
    assert!(r.accepted, "{:?}", r.reasons);
    let result = r.result.unwrap();
    let digest = result["digest"].as_str().unwrap().to_string();
    assert!(digest.starts_with("sha256:"));
    assert_eq!(result["entries"], 1);
    assert_eq!(result["existing"], false);
    let hex = &digest[7..];
    assert_eq!(
        std::fs::read_to_string(k.dir.path().join("quarantine").join(hex).join("hello")).unwrap(),
        "hi\n"
    );

    // Install it, once root's approval names the digest.
    std::fs::create_dir_all(k.dir.path().join("approvals")).unwrap();
    std::fs::write(
        k.dir.path().join("approvals/demo.yaml"),
        APPROVAL
            .replace("server: postgres", "server: demo")
            .replace(DIGEST, &digest),
    )
    .unwrap();
    let r = call(
        &k.admin(),
        &json!({"type":"install-package","server":"demo","digest":digest}),
    )
    .await
    .unwrap();
    assert!(r.accepted, "{:?}", r.reasons);
    assert!(k
        .dir
        .path()
        .join("packages/demo")
        .join(hex)
        .join("hello")
        .is_file());

    let audit = k.audit();
    assert_eq!(audit[0]["request"], json!({"type":"stage-package"}));
    assert_eq!(
        audit[0]["result"]["digest"], digest,
        "the digest is audited"
    );
    assert_eq!(audit[1]["result"]["existing"], false);
    k.task.abort();
}

#[tokio::test]
async fn descriptors_are_refused_with_any_other_request_and_required_for_staging() {
    use std::os::unix::io::AsFd;
    let k = start(us(), None);
    let file = archive_fd(&tiny_archive());
    let r = call_with_fd(&k.admin(), &json!({"type":"rerender"}), file.as_fd())
        .await
        .unwrap();
    assert!(!r.accepted);
    assert_eq!(
        r.reasons,
        ["a file descriptor was sent with a rerender request; only stage-package takes one"]
    );
    let r = call_with_fd(
        &k.units(),
        &json!({"type":"profile","server":"x"}),
        file.as_fd(),
    )
    .await
    .unwrap();
    assert!(
        r.reasons[0].contains("only stage-package takes one"),
        "{:?}",
        r.reasons
    );

    let r = call(&k.admin(), &json!({"type":"stage-package"}))
        .await
        .unwrap();
    assert!(!r.accepted);
    assert!(
        r.reasons[0].contains("exactly one file descriptor"),
        "{:?}",
        r.reasons
    );
    let r = call_with_fd(
        &k.admin(),
        &json!({"type":"stage-package","path":"/tmp/x.tar"}),
        file.as_fd(),
    )
    .await
    .unwrap();
    assert!(r.reasons[0].contains("unknown field"), "{:?}", r.reasons);
    // A stage-package on the units socket never reaches the handler.
    let r = call_with_fd(&k.units(), &json!({"type":"stage-package"}), file.as_fd())
        .await
        .unwrap();
    assert_eq!(
        r.reasons,
        ["stage-package requests are not accepted on this socket"]
    );
    assert!(
        !k.dir.path().join("quarantine").exists(),
        "nothing was staged"
    );
    k.task.abort();
}
