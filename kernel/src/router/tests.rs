//! Deterministic router tests (ADR-0017 d6): inputs in, outputs checked.
//! No sockets, no timing.

use std::collections::BTreeSet;
use std::time::Duration;

use serde_json::{json, Value};

use super::agent::advertised_capabilities;
use super::session::Origin;
use super::*;
use crate::jsonrpc::parser;

// ── harness ─────────────────────────────────────────────────────────────────

fn msg(v: Value) -> Message {
    parser::parse_value(v).expect("test message is valid")
}

fn router() -> Router {
    Router::new(RouterSettings {
        connect_timeout: Duration::from_secs(10),
    })
}

fn perms(servers: &[&str]) -> Permissions {
    Permissions {
        username: Some("alice".into()),
        servers: servers
            .iter()
            .map(|s| s.to_string())
            .collect::<BTreeSet<_>>(),
        exec: false,
        full_access: false,
    }
}

const C1: ConnId = ConnId(1);

fn peer(uid: u32) -> PeerInfo {
    PeerInfo {
        uid,
        gid: uid,
        pid: 4242,
    }
}

/// The messages sent to `dest`, in order.
fn sent_to(outputs: &[Output], dest: Dest) -> Vec<Value> {
    outputs
        .iter()
        .filter_map(|o| match o {
            Output::Send { dest: d, message } if *d == dest => {
                Some(serde_json::to_value(message_value(message)).unwrap())
            }
            _ => None,
        })
        .collect()
}

fn message_value(m: &Message) -> Value {
    match m {
        Message::Request(r) => serde_json::to_value(r).unwrap(),
        Message::Response(r) => serde_json::to_value(r).unwrap(),
        Message::Notification(n) => serde_json::to_value(n).unwrap(),
    }
}

fn audits(outputs: &[Output]) -> Vec<AuditEvent> {
    outputs
        .iter()
        .filter_map(|o| match o {
            Output::Audit(a) => Some(a.event),
            _ => None,
        })
        .collect()
}

/// An agent connected, resolved and initialized.
fn ready_agent(r: &mut Router, conn: ConnId, uid: u32) {
    r.handle(Input::AgentConnected {
        conn,
        peer: peer(uid),
    });
    r.handle(Input::PermissionsResolved {
        conn,
        permissions: perms(&["postgres"]),
    });
    r.handle(Input::AgentMessage {
        conn,
        message: msg(json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{}}})),
    });
    r.handle(Input::AgentMessage {
        conn,
        message: msg(json!({"jsonrpc":"2.0","method":"notifications/initialized"})),
    });
}

/// The ID of the initialize request the router sent on a session.
fn init_id(outputs: &[Output], s: SessionId) -> Value {
    let reqs = sent_to(outputs, Dest::Session(s));
    let init = reqs
        .iter()
        .find(|m| m["method"] == "initialize")
        .expect("initialize sent");
    init["id"].clone()
}

fn server_init_ok(id: Value, version: &str) -> Message {
    msg(json!({"jsonrpc":"2.0","id":id,"result":{
        "protocolVersion": version,
        "capabilities": {"tools":{}},
        "serverInfo": {"name":"postgres","version":"2.1.0"},
        "instructions": "Use query for reads."
    }}))
}

/// Open a session outside `handle` and discard the outputs that opening it
/// produced, as `handle` would have returned them to the driver.
fn open(r: &mut Router, owner: SessionOwner, target: SessionTarget) -> SessionId {
    let s = r.ensure_session(owner, target);
    r.out.clear();
    s
}

fn installed(server: &str) -> SessionTarget {
    SessionTarget::Installed {
        server: server.into(),
    }
}

// ── agents ──────────────────────────────────────────────────────────────────

#[test]
fn connect_asks_for_permissions_and_audits() {
    let mut r = router();
    let out = r.handle(Input::AgentConnected {
        conn: C1,
        peer: peer(1000),
    });
    assert_eq!(audits(&out), vec![AuditEvent::AgentConnected]);
    assert!(out.contains(&Output::ResolvePermissions {
        conn: C1,
        uid: 1000
    }));
}

#[test]
fn messages_before_permissions_are_held_then_answered() {
    let mut r = router();
    r.handle(Input::AgentConnected {
        conn: C1,
        peer: peer(1000),
    });
    let out = r.handle(Input::AgentMessage {
        conn: C1,
        message: msg(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}})),
    });
    assert!(
        sent_to(&out, Dest::Agent(C1)).is_empty(),
        "nothing answered before identification"
    );

    let out = r.handle(Input::PermissionsResolved {
        conn: C1,
        permissions: perms(&[]),
    });
    let replies = sent_to(&out, Dest::Agent(C1));
    assert_eq!(replies.len(), 1);
    let result = &replies[0]["result"];
    // The kernel answers with the one revision it supports (ADR-0018 d15).
    assert_eq!(result["protocolVersion"], "2025-11-25");
    assert_eq!(result["capabilities"], advertised_capabilities());
    assert_eq!(result["serverInfo"]["name"], "kbi-kernel");
}

#[test]
fn initialize_once_and_initialize_first() {
    let mut r = router();
    r.handle(Input::AgentConnected {
        conn: C1,
        peer: peer(1000),
    });
    r.handle(Input::PermissionsResolved {
        conn: C1,
        permissions: perms(&[]),
    });

    // Ping works before initialize; other methods do not.
    let out = r.handle(Input::AgentMessage {
        conn: C1,
        message: msg(json!({"jsonrpc":"2.0","id":"p","method":"ping"})),
    });
    assert_eq!(sent_to(&out, Dest::Agent(C1))[0]["result"], json!({}));
    let out = r.handle(Input::AgentMessage {
        conn: C1,
        message: msg(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})),
    });
    let e = &sent_to(&out, Dest::Agent(C1))[0];
    assert_eq!(e["id"], 2);
    assert_eq!(e["error"]["code"], -32600);

    r.handle(Input::AgentMessage {
        conn: C1,
        message: msg(json!({"jsonrpc":"2.0","id":3,"method":"initialize","params":{}})),
    });
    let out = r.handle(Input::AgentMessage {
        conn: C1,
        message: msg(json!({"jsonrpc":"2.0","id":4,"method":"initialize","params":{}})),
    });
    let e = &sent_to(&out, Dest::Agent(C1))[0];
    assert_eq!(e["id"], 4);
    assert_eq!(e["error"]["code"], -32600);
}

#[test]
fn client_capabilities_are_recorded() {
    let mut r = router();
    r.handle(Input::AgentConnected {
        conn: C1,
        peer: peer(1000),
    });
    r.handle(Input::PermissionsResolved {
        conn: C1,
        permissions: perms(&[]),
    });
    r.handle(Input::AgentMessage {
        conn: C1,
        message: msg(
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                "protocolVersion":"2025-11-25",
                "capabilities":{"sampling":{},"roots":{"listChanged":true}},
                "clientInfo":{"name":"claude-code","version":"1"}
            }}),
        ),
    });
    let client = r.agents[&C1].client.clone().unwrap();
    assert!(client.sampling && client.roots && client.roots_list_changed && !client.elicitation);
    assert_eq!(client.client_info["name"], "claude-code");
}

#[test]
fn unknown_methods_after_initialize() {
    let mut r = router();
    ready_agent(&mut r, C1, 1000);
    let out = r.handle(Input::AgentMessage {
        conn: C1,
        message: msg(json!({"jsonrpc":"2.0","id":9,"method":"nope/never"})),
    });
    assert_eq!(sent_to(&out, Dest::Agent(C1))[0]["error"]["code"], -32601);
}

#[test]
fn failed_permissions_close_the_connection() {
    let mut r = router();
    r.handle(Input::AgentConnected {
        conn: C1,
        peer: peer(1000),
    });
    let out = r.handle(Input::PermissionsFailed {
        conn: C1,
        reason: "no such user".into(),
    });
    assert_eq!(audits(&out), vec![AuditEvent::AgentRefused]);
    assert!(out.contains(&Output::CloseAgent { conn: C1 }));
    assert!(r.agents.is_empty());
}

#[test]
fn too_many_messages_before_identification_close_the_connection() {
    let mut r = router();
    r.handle(Input::AgentConnected {
        conn: C1,
        peer: peer(1000),
    });
    let mut closed = false;
    for i in 0..100 {
        let out = r.handle(Input::AgentMessage {
            conn: C1,
            message: msg(json!({"jsonrpc":"2.0","id":i,"method":"ping"})),
        });
        if out.contains(&Output::CloseAgent { conn: C1 }) {
            closed = true;
            break;
        }
    }
    assert!(closed);
}

#[test]
fn malformed_agent_input_is_answered_and_audited() {
    let mut r = router();
    ready_agent(&mut r, C1, 1000);
    let error = parser::parse("{not json").unwrap_err();
    let out = r.handle(Input::AgentMalformed { conn: C1, error });
    assert_eq!(audits(&out), vec![AuditEvent::MalformedInput]);
    let e = &sent_to(&out, Dest::Agent(C1))[0];
    assert_eq!(e["id"], Value::Null);
    assert_eq!(e["error"]["code"], -32700);

    // A malformed response is audited but never answered.
    let error = parser::parse(r#"{"jsonrpc":"2.0","result":{}}"#).unwrap_err();
    let out = r.handle(Input::AgentMalformed { conn: C1, error });
    assert_eq!(audits(&out), vec![AuditEvent::MalformedInput]);
    assert!(sent_to(&out, Dest::Agent(C1)).is_empty());
}

#[test]
fn unexpected_agent_responses_are_dropped() {
    let mut r = router();
    ready_agent(&mut r, C1, 1000);
    let out = r.handle(Input::AgentMessage {
        conn: C1,
        message: msg(json!({"jsonrpc":"2.0","id":5,"result":{}})),
    });
    assert_eq!(audits(&out), vec![AuditEvent::ResponseDropped]);
    assert!(sent_to(&out, Dest::Agent(C1)).is_empty());
}

#[test]
fn closing_audits_and_forgets() {
    let mut r = router();
    ready_agent(&mut r, C1, 1000);
    let out = r.handle(Input::AgentClosed {
        conn: C1,
        reason: CloseReason::QueueFull,
    });
    assert_eq!(audits(&out), vec![AuditEvent::AgentClosed]);
    assert!(r.agents.is_empty());
    // Messages for a closed connection are ignored.
    assert!(r
        .handle(Input::AgentMessage {
            conn: C1,
            message: msg(json!({"jsonrpc":"2.0","id":1,"method":"ping"}))
        })
        .is_empty());
}

// ── sessions ────────────────────────────────────────────────────────────────

#[test]
fn sessions_are_keyed_by_owner_and_target() {
    let mut r = router();
    let a = r.ensure_session(SessionOwner::Agent(1000), installed("postgres"));
    let out = std::mem::take(&mut r.out);
    assert!(out.contains(&Output::OpenSession {
        session: a,
        target: installed("postgres")
    }));
    assert!(out.contains(&Output::StartTimer {
        timer: TimerId::Connect(a),
        after: Duration::from_secs(10)
    }));
    assert_eq!(audits(&out), vec![AuditEvent::SessionOpened]);

    // Same owner and target: the same session, nothing new.
    assert_eq!(
        r.ensure_session(SessionOwner::Agent(1000), installed("postgres")),
        a
    );
    assert!(r.out.is_empty());

    // Another agent, or the kernel's control session: a separate session (ADR-0007 d1).
    let b = r.ensure_session(SessionOwner::Agent(1001), installed("postgres"));
    let c = r.ensure_session(SessionOwner::Control, installed("postgres"));
    assert!(a != b && b != c && a != c);
}

#[test]
fn server_handshake_and_queue_flush() {
    let mut r = router();
    ready_agent(&mut r, C1, 1000);
    let s = open(&mut r, SessionOwner::Agent(1000), installed("postgres"));
    r.out.clear();
    for n in 1..=2 {
        let request = Request::new(
            RequestId::Number(100 + n),
            "tools/call",
            Some(json!({"name":"query"})),
        );
        r.submit(
            s,
            request,
            Origin::Agent {
                conn: C1,
                original_id: RequestId::Number(n),
            },
        );
    }
    assert!(r.out.is_empty(), "queued until ready");

    let out = r.handle(Input::SessionConnected { session: s });
    let sent = sent_to(&out, Dest::Session(s));
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["method"], "initialize");
    assert_eq!(sent[0]["params"]["protocolVersion"], "2025-11-25");
    // No client capabilities before Phase 11 (ADR-0007 d10, ADR-0018 d1).
    assert_eq!(sent[0]["params"]["capabilities"], json!({}));
    assert_eq!(sent[0]["params"]["clientInfo"]["name"], "kbi-kernel");

    let out = r.handle(Input::SessionMessage {
        session: s,
        message: server_init_ok(init_id(&out, s), "2025-11-25"),
    });
    let sent = sent_to(&out, Dest::Session(s));
    assert_eq!(sent[0]["method"], "notifications/initialized");
    assert_eq!(sent[1]["id"], 101);
    assert_eq!(sent[2]["id"], 102);
    assert_eq!(audits(&out), vec![AuditEvent::SessionReady]);

    let session = &r.sessions[&s];
    assert_eq!(session.revision.as_deref(), Some("2025-11-25"));
    assert_eq!(
        session.instructions.as_deref(),
        Some("Use query for reads.")
    );
    assert_eq!(session.server_info["name"], "postgres");

    // Once ready, submissions go straight out.
    r.submit(
        s,
        Request::new(RequestId::Number(103), "tools/list", None),
        Origin::Kernel,
    );
    assert_eq!(
        sent_to(&std::mem::take(&mut r.out), Dest::Session(s))[0]["id"],
        103
    );
}

#[test]
fn unsupported_revision_closes_the_session_with_a_reason() {
    let mut r = router();
    ready_agent(&mut r, C1, 1000);
    let s = open(&mut r, SessionOwner::Agent(1000), installed("notes"));
    r.submit(
        s,
        Request::new(RequestId::Number(50), "tools/call", None),
        Origin::Agent {
            conn: C1,
            original_id: RequestId::Number(7),
        },
    );
    let out = r.handle(Input::SessionConnected { session: s });
    let out = r.handle(Input::SessionMessage {
        session: s,
        message: server_init_ok(init_id(&out, s), "2025-03-26"),
    });

    assert_eq!(
        audits(&out),
        vec![AuditEvent::SessionRefused, AuditEvent::SessionFailed]
    );
    assert!(out.contains(&Output::CloseSession { session: s }));
    assert!(
        sent_to(&out, Dest::Session(s)).is_empty(),
        "no initialized notification"
    );
    let e = &sent_to(&out, Dest::Agent(C1))[0];
    assert_eq!(e["id"], 7);
    let reason = e["error"]["data"].as_str().unwrap();
    assert!(
        reason.contains("2025-03-26") && reason.contains("2025-11-25"),
        "{reason}"
    );
    assert!(r.sessions.is_empty());
}

#[test]
fn initialize_error_fails_the_session() {
    let mut r = router();
    let s = open(&mut r, SessionOwner::Control, installed("notes"));
    let out = r.handle(Input::SessionConnected { session: s });
    let id = init_id(&out, s);
    let out = r.handle(Input::SessionMessage {
        session: s,
        message: msg(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":"boom"}})),
    });
    assert_eq!(audits(&out), vec![AuditEvent::SessionFailed]);
    assert!(out.contains(&Output::CloseSession { session: s }));
}

#[test]
fn connect_failure_fails_queued_requests_without_closing() {
    let mut r = router();
    ready_agent(&mut r, C1, 1000);
    let s = open(&mut r, SessionOwner::Agent(1000), installed("postgres"));
    r.submit(
        s,
        Request::new(RequestId::Number(60), "tools/call", None),
        Origin::Agent {
            conn: C1,
            original_id: RequestId::String("q".into()),
        },
    );
    let out = r.handle(Input::SessionConnectFailed {
        session: s,
        reason: "No such file or directory".into(),
    });
    assert!(!out.contains(&Output::CloseSession { session: s }));
    let e = &sent_to(&out, Dest::Agent(C1))[0];
    assert_eq!(e["id"], "q");
    assert_eq!(e["error"]["message"], "server postgres is unavailable");
    // The next request opens a fresh session.
    let s2 = open(&mut r, SessionOwner::Agent(1000), installed("postgres"));
    assert_ne!(s, s2);
}

#[test]
fn connect_timeout_only_before_ready() {
    let mut r = router();
    let s = open(&mut r, SessionOwner::Control, installed("slow"));
    let out = r.handle(Input::TimerFired {
        timer: TimerId::Connect(s),
    });
    assert!(out.contains(&Output::CloseSession { session: s }));
    assert_eq!(audits(&out), vec![AuditEvent::SessionFailed]);

    let s = open(&mut r, SessionOwner::Control, installed("fast"));
    let out = r.handle(Input::SessionConnected { session: s });
    r.handle(Input::SessionMessage {
        session: s,
        message: server_init_ok(init_id(&out, s), "2025-11-25"),
    });
    assert!(r
        .handle(Input::TimerFired {
            timer: TimerId::Connect(s)
        })
        .is_empty());
}

#[test]
fn server_requests_ping_answered_others_refused() {
    let mut r = router();
    let s = open(&mut r, SessionOwner::Control, installed("postgres"));
    let out = r.handle(Input::SessionConnected { session: s });
    r.handle(Input::SessionMessage {
        session: s,
        message: server_init_ok(init_id(&out, s), "2025-11-25"),
    });

    let out = r.handle(Input::SessionMessage {
        session: s,
        message: msg(json!({"jsonrpc":"2.0","id":"sp","method":"ping"})),
    });
    assert_eq!(
        sent_to(&out, Dest::Session(s))[0],
        json!({"jsonrpc":"2.0","id":"sp","result":{}})
    );

    for method in ["sampling/createMessage", "elicitation/create", "roots/list"] {
        let out = r.handle(Input::SessionMessage {
            session: s,
            message: msg(json!({"jsonrpc":"2.0","id":1,"method":method,"params":{}})),
        });
        assert_eq!(
            audits(&out),
            vec![AuditEvent::ServerRequestRefused],
            "{method}"
        );
        assert_eq!(
            sent_to(&out, Dest::Session(s))[0]["error"]["code"],
            -32601,
            "{method}"
        );
    }
}

#[test]
fn session_close_fails_waiting_requests_and_forgets_the_session() {
    let mut r = router();
    ready_agent(&mut r, C1, 1000);
    let s = open(&mut r, SessionOwner::Agent(1000), installed("postgres"));
    r.submit(
        s,
        Request::new(RequestId::Number(70), "tools/call", None),
        Origin::Agent {
            conn: C1,
            original_id: RequestId::Number(8),
        },
    );
    let out = r.handle(Input::SessionClosed {
        session: s,
        reason: CloseReason::Eof,
    });
    assert_eq!(
        audits(&out),
        vec![AuditEvent::SessionClosed, AuditEvent::SessionFailed]
    );
    assert_eq!(sent_to(&out, Dest::Agent(C1))[0]["id"], 8);
    assert!(!out.contains(&Output::CloseSession { session: s }));
    assert!(r.session_index.is_empty());
}

#[test]
fn malformed_server_input() {
    let mut r = router();
    let s = open(&mut r, SessionOwner::Control, installed("postgres"));
    let error = parser::parse(r#"{"jsonrpc":"2.0","id":3,"method":7}"#).unwrap_err();
    let out = r.handle(Input::SessionMalformed { session: s, error });
    assert_eq!(audits(&out), vec![AuditEvent::MalformedInput]);
    assert_eq!(sent_to(&out, Dest::Session(s))[0]["id"], 3);
}

#[test]
fn stray_server_responses_are_dropped() {
    let mut r = router();
    let s = open(&mut r, SessionOwner::Control, installed("postgres"));
    let out = r.handle(Input::SessionMessage {
        session: s,
        message: msg(json!({"jsonrpc":"2.0","id":999,"result":{}})),
    });
    assert_eq!(audits(&out), vec![AuditEvent::ResponseDropped]);
}

// ── capabilities and targets ────────────────────────────────────────────────

/// Every capability advertised to agents must have its handlers (ADR-0018 d1).
#[test]
fn advertised_capabilities_are_implemented() {
    let required: &[(&str, &[&str])] = &[
        ("tools", &["tools/list", "tools/call"]),
        ("resources", &["resources/list", "resources/read"]),
        ("prompts", &["prompts/list", "prompts/get"]),
        ("completions", &["completion/complete"]),
        ("logging", &["logging/setLevel"]),
    ];
    let caps = advertised_capabilities();
    let caps = caps.as_object().expect("capabilities object");
    for name in caps.keys() {
        let (_, methods) = required
            .iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("no handler list for advertised capability {name}"));
        let mut r = router();
        ready_agent(&mut r, C1, 1000);
        for method in *methods {
            let out = r.handle(Input::AgentMessage {
                conn: C1,
                message: msg(json!({"jsonrpc":"2.0","id":1,"method":method,"params":{}})),
            });
            let replies = sent_to(&out, Dest::Agent(C1));
            assert!(
                replies.iter().all(|m| m["error"]["code"] != -32601),
                "{name} is advertised but {method} is not handled"
            );
        }
    }
}

#[test]
fn targets_follow_the_socket_layout() {
    assert_eq!(
        target_for("core-fs", "alice"),
        SessionTarget::PerAgent {
            server: "core-fs".into(),
            user: "alice".into()
        }
    );
    assert_eq!(
        target_for("policy", "alice"),
        SessionTarget::System {
            server: "policy".into()
        }
    );
    assert_eq!(target_for("postgres", "alice"), installed("postgres"));
}
