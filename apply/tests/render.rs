//! The renderer's tests (ADR-0008 d17):
//!
//! - **golden files** per ring, transport, network mode and identity, under
//!   `tests/golden/<case>/`. `KBI_BLESS=1 cargo test -p kbi-apply --test
//!   render` rewrites them; a rewritten golden is reviewed like code;
//! - a **round trip**: each rendered unit is parsed back, systemd's way, and
//!   the exact directives and values are asserted;
//! - **hostile values** in every field a request supplies.
//!
//! Rendering is called directly, without the checks in front of it, so the
//! encoders are shown safe on their own.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use kbi_apply::render::unit;
use kbi_apply::requests::{parse, UnitRequest};
use kbi_apply::Layout;
use kbi_apply_protocol::RequestType;
use serde_json::{json, Value};

fn digest(prefix: &str) -> String {
    format!("sha256:{prefix}{}", "0".repeat(64 - prefix.len()))
}

/// The installed layout, without looking up the kernel group.
fn installed() -> Layout {
    let mut l = Layout::installed();
    l.kernel_gid = None;
    l
}

fn limits(memory: u64, tasks: u32, cpu: u32) -> Value {
    json!({"memory": memory, "tasks": tasks, "cpu": cpu})
}

const M: u64 = 1 << 20;
const G: u64 = 1 << 30;

/// Every golden case: a name and its request.
fn cases() -> Vec<(&'static str, Value)> {
    vec![
        // architecture.md 3.7: Ring 1, socket, direct, loopback database.
        (
            "postgres",
            json!({
                "type": "unit", "server": "postgres", "ring": 1,
                "package": {"version": "2.1.0", "digest": digest("9c1e")},
                "transport": "socket", "entry": "bin/mcp-postgres",
                "network": {"mode": "direct", "ranges": ["127.0.0.1/32", "::1/128"], "ports": [5432]},
                "limits": limits(G, 64, 50), "sessions": 4
            }),
        ),
        // 3.8: Ring 1, remote HTTP through the shim, proxied. The entry is
        // unused by shim units until Phase 8 adds the transport fields.
        (
            "github",
            json!({
                "type": "unit", "server": "github", "ring": 1,
                "package": {"version": "1.4.0", "digest": digest("41d7")},
                "transport": "http-remote", "entry": "SKILL.md",
                "credentials": ["oauth"],
                "network": {"mode": "proxied", "hosts": ["mcp.example.com:443"]},
                "limits": limits(512 * M, 32, 25), "sessions": 4
            }),
        ),
        // 3.9: Ring 2, stdio through the shim, no network.
        (
            "sketchybot",
            json!({
                "type": "unit", "server": "sketchybot", "ring": 2,
                "package": {"version": "0.3.1", "digest": digest("b07a")},
                "transport": "stdio", "entry": "index.js",
                "network": {"mode": "none"},
                "limits": limits(256 * M, 64, 10), "sessions": 1
            }),
        ),
        // 3.11: per-agent, Ring 1, stdio, no network.
        (
            "notes",
            json!({
                "type": "per-agent-unit", "server": "notes", "ring": 1,
                "package": {"version": "0.9.0", "digest": digest("77ab")},
                "transport": "stdio", "entry": "notes.py",
                "network": {"mode": "none"},
                "limits": limits(512 * M, 64, 50), "sessions": 1,
                "home_access": "read-write"
            }),
        ),
        // Ring 1 with every request-supplied field, a home grant
        // (ProtectHome=tmpfs, ADR-0028 d2) and the resolver stub.
        (
            "builder",
            json!({
                "type": "unit", "server": "builder", "ring": 1,
                "package": {"version": "3.0.0-rc.1+b7", "digest": digest("c3d4")},
                "transport": "socket", "entry": "bin/build server",
                "args": ["--root", "/srv/data", "--label", "50% \"done\" $HOME"],
                "env": {"BUILD_MODE": "release", "NOTE": "a:b %x \\ $y"},
                "credentials": ["api-token"],
                "network": {"mode": "direct", "ranges": ["192.168.1.0/24"], "ports": [8080], "resolver": "system"},
                "paths": {"read_write": ["/srv/data"], "read_only": ["/home/alice/projects"]},
                "limits": limits(2 * G, 128, 200), "capabilities": ["CAP_NET_BIND_SERVICE"],
                "sessions": 8
            }),
        ),
        // Ring 0, granted by root: no syscall filter; capabilities allowed
        // (ADR-0028 d3).
        (
            "localadmin",
            json!({
                "type": "unit", "server": "localadmin", "ring": 0,
                "package": {"version": "1.0.0", "digest": digest("0a0a")},
                "transport": "socket", "entry": "bin/admin",
                "network": {"mode": "none"},
                "limits": limits(256 * M, 32, 100), "capabilities": ["CAP_NET_BIND_SERVICE"],
                "sessions": 2
            }),
        ),
        // Ring 2 with grants beneath /srv (TemporaryFileSystem instead of
        // InaccessiblePaths, ADR-0028 d2) and beneath the /var tmpfs.
        (
            "scanner",
            json!({
                "type": "unit", "server": "scanner", "ring": 2,
                "package": {"version": "2.2.0", "digest": digest("5ca9")},
                "transport": "socket", "entry": "scanner",
                "network": {"mode": "none"},
                "paths": {"read_only": ["/srv/reference", "/var/lib/scans"]},
                "limits": limits(128 * M, 16, 20), "sessions": 1
            }),
        ),
        // Per-agent, Ring 1, remote HTTP, proxied: one runtime directory
        // per instance.
        (
            "mail",
            json!({
                "type": "per-agent-unit", "server": "mail", "ring": 1,
                "package": {"version": "0.5.0", "digest": digest("a011")},
                "transport": "http-remote", "entry": "SKILL.md",
                "credentials": ["oauth"],
                "network": {"mode": "proxied", "hosts": ["mail.example.com:443"]},
                "limits": limits(256 * M, 32, 25), "sessions": 1,
                "home_access": "read-only"
            }),
        ),
    ]
}

fn kind_of(req: &Value) -> RequestType {
    RequestType::parse(req["type"].as_str().unwrap()).unwrap()
}

fn render(req: &Value) -> Result<Vec<(String, String)>, Vec<String>> {
    let parsed: UnitRequest = parse(req)?;
    let files = unit::render(&parsed, kind_of(req), &installed())?;
    Ok(files
        .into_iter()
        .map(|f| {
            assert_eq!(f.path.parent().unwrap(), Path::new("/etc/systemd/system"));
            assert_eq!(f.mode, 0o644);
            (
                f.path.file_name().unwrap().to_string_lossy().into_owned(),
                String::from_utf8(f.contents).unwrap(),
            )
        })
        .collect())
}

fn golden_dir(case: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(case)
}

#[test]
fn rendered_units_match_their_golden_files() {
    let bless = std::env::var("KBI_BLESS").as_deref() == Ok("1");
    let mut mismatches = Vec::new();
    for (case, req) in cases() {
        let dir = golden_dir(case);
        let files = render(&req).unwrap_or_else(|e| panic!("{case}: {e:?}"));
        if bless {
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
        }
        let mut expected: Vec<String> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        expected.sort();
        let mut names: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();
        names.sort();
        if bless {
            for (name, text) in &files {
                std::fs::write(dir.join(name), text).unwrap();
            }
            continue;
        }
        assert_eq!(names, expected, "{case}: the files rendered");
        for (name, text) in &files {
            let golden = std::fs::read_to_string(dir.join(name)).unwrap();
            if &golden != text {
                mismatches.push(format!(
                    "{case}/{name}:\n--- golden\n{golden}\n--- rendered\n{text}"
                ));
            }
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

// ── parsing a unit back, the way systemd reads it ────────────────────────────

/// Directives as `(section, key, raw value)`, in order. Comments and blank
/// lines are skipped; any other line must be a section or a directive.
fn directives(text: &str) -> Vec<(String, String, String)> {
    let mut section = String::new();
    let mut out = Vec::new();
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.to_string();
            continue;
        }
        let (k, v) = line
            .split_once('=')
            .unwrap_or_else(|| panic!("not a directive: {line:?}"));
        assert!(
            !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric()),
            "bad key in {line:?}"
        );
        assert!(!v.ends_with('\\'), "a line continuation in {line:?}");
        out.push((section.clone(), k.to_string(), v.to_string()));
    }
    out
}

/// Split a value into words: double-quoted words have `\\`, `\"` and `\:`
/// unescaped; unquoted words split at whitespace. Then `%%` becomes `%`,
/// and on command lines `$$` becomes `$`.
fn words(value: &str, command: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = value.chars().peekable();
    loop {
        while chars.peek() == Some(&' ') {
            chars.next();
        }
        let Some(&first) = chars.peek() else { break };
        let mut w = String::new();
        let quoted = first == '"';
        if quoted {
            chars.next();
            loop {
                match chars.next().expect("an unterminated quote") {
                    '"' => break,
                    '\\' => match chars.next().expect("a dangling escape") {
                        c @ ('\\' | '"' | ':') => {
                            if c == ':' {
                                // Kept escaped: it is part of a bind path.
                                w.push('\\');
                            }
                            w.push(c)
                        }
                        c => panic!("unexpected escape \\{c} in {value:?}"),
                    },
                    c => w.push(c),
                }
            }
            assert!(
                matches!(chars.peek(), None | Some(' ')),
                "a quoted word runs into the next in {value:?}"
            );
        } else {
            while let Some(&c) = chars.peek() {
                if c == ' ' {
                    break;
                }
                assert!(
                    c != '"' && c != '\\',
                    "a stray quote or escape in {value:?}"
                );
                w.push(c);
                chars.next();
            }
        }
        let mut s = w.replace("%%", "\u{0}");
        // The encoders double every % in a quoted word, so a lone one would
        // be a specifier systemd expands.
        assert!(
            !(quoted && s.contains('%')),
            "a specifier in quoted {value:?}"
        );
        s = s.replace('\u{0}', "%");
        if command {
            s = s.replace("$$", "$");
        }
        out.push(s);
    }
    out
}

/// A bind path word with its `\:` escapes undone.
fn bind(word: &str) -> String {
    word.replace("\\:", ":")
}

fn service(files: &[(String, String)]) -> &str {
    &files
        .iter()
        .find(|(n, _)| n.ends_with(".service"))
        .unwrap()
        .1
}

fn values(d: &[(String, String, String)], key: &str) -> Vec<String> {
    d.iter()
        .filter(|(_, k, _)| k == key)
        .map(|(_, _, v)| v.clone())
        .collect()
}

#[test]
fn the_postgres_unit_has_exactly_these_directives() {
    let req = &cases()[0].1;
    let files = render(req).unwrap();
    let pkg = "/var/lib/kbi/packages/postgres/9c1e000000000000000000000000000000000000000000000000000000000000";
    let expected: Vec<(&str, &str, String)> = vec![
        ("Unit", "Description", "KBI MCP Server: postgres".into()),
        ("Unit", "BindsTo", "kbi-mcp-postgres.socket".into()),
        ("Service", "Type", "simple".into()),
        (
            "Service",
            "ExecStart",
            format!("\"{pkg}/bin/mcp-postgres\""),
        ),
        (
            "Service",
            "LoadCredential",
            "config:/etc/kbi/config/postgres/config".into(),
        ),
        ("Service", "Environment", "KBI_CONFIG=%d/config".into()),
        ("Service", "StandardInput", "null".into()),
        ("Service", "StandardOutput", "journal".into()),
        ("Service", "StandardError", "journal".into()),
        ("Service", "User", "kbi-mcp-postgres".into()),
        ("Service", "Group", "kbi-mcp-postgres".into()),
        ("Service", "StateDirectory", "kbi/servers/postgres".into()),
        ("Service", "StateDirectoryMode", "0700".into()),
        ("Service", "ProtectSystem", "strict".into()),
        ("Service", "ProtectHome", "yes".into()),
        ("Service", "PrivateTmp", "yes".into()),
        ("Service", "PrivateDevices", "yes".into()),
        ("Service", "PrivateMounts", "yes".into()),
        ("Service", "RemoveIPC", "yes".into()),
        ("Service", "PrivateNetwork", "no".into()),
        (
            "Service",
            "RestrictAddressFamilies",
            "AF_UNIX AF_INET AF_INET6".into(),
        ),
        ("Service", "IPAddressAllow", "127.0.0.1/32 ::1/128".into()),
        ("Service", "IPAddressDeny", "any".into()),
        ("Service", "CapabilityBoundingSet", "".into()),
        ("Service", "AmbientCapabilities", "".into()),
        ("Service", "NoNewPrivileges", "yes".into()),
        ("Service", "RestrictSUIDSGID", "yes".into()),
        ("Service", "SystemCallFilter", "@system-service".into()),
        (
            "Service",
            "SystemCallFilter",
            "~@mount @reboot @swap @raw-io @clock @cpu-emulation @debug @obsolete @privileged"
                .into(),
        ),
        ("Service", "SystemCallErrorNumber", "EPERM".into()),
        ("Service", "MemoryMax", "1G".into()),
        ("Service", "MemoryHigh", "768M".into()),
        ("Service", "CPUQuota", "50%".into()),
        ("Service", "TasksMax", "64".into()),
        ("Service", "Environment", "KBI_RING=1".into()),
        ("Service", "Environment", "KBI_SERVER_NAME=postgres".into()),
        ("Service", "Restart", "on-failure".into()),
        ("Service", "RestartSec", "3".into()),
    ];
    let got = directives(service(&files));
    let got: Vec<(&str, &str, String)> = got
        .iter()
        .map(|(s, k, v)| (s.as_str(), k.as_str(), v.clone()))
        .collect();
    assert_eq!(got, expected);

    let socket = &files
        .iter()
        .find(|(n, _)| n.ends_with(".socket"))
        .unwrap()
        .1;
    let got: Vec<(String, String, String)> = directives(socket);
    let expected: Vec<(String, String, String)> = [
        ("Unit", "Description", "KBI MCP Server Socket: postgres"),
        ("Unit", "PartOf", "kbi.target"),
        ("Socket", "ListenStream", "/run/kbi/servers/postgres.sock"),
        ("Socket", "SocketMode", "0660"),
        ("Socket", "SocketGroup", "kbi-system"),
        ("Socket", "Accept", "no"),
        ("Socket", "FileDescriptorName", "mcp"),
        ("Install", "WantedBy", "kbi.target"),
    ]
    .iter()
    .map(|(s, k, v)| (s.to_string(), k.to_string(), v.to_string()))
    .collect();
    assert_eq!(got, expected);
}

#[test]
fn request_values_round_trip_through_their_encoders() {
    let req = &cases()[4].1; // builder
    let files = render(req).unwrap();
    let d = directives(service(&files));
    let exec = words(&values(&d, "ExecStart")[0], true);
    let pkg = "/var/lib/kbi/packages/builder/c3d4000000000000000000000000000000000000000000000000000000000000";
    assert_eq!(
        exec,
        [
            format!("{pkg}/bin/build server"),
            "--root".into(),
            "/srv/data".into(),
            "--label".into(),
            "50% \"done\" $HOME".into()
        ]
    );
    let env: Vec<String> = values(&d, "Environment")
        .iter()
        .flat_map(|v| words(v, false))
        .collect();
    assert_eq!(
        env,
        [
            "KBI_CONFIG=%d/config",
            "BUILD_MODE=release",
            "NOTE=a:b %x \\ $y",
            "KBI_RING=1",
            "KBI_SERVER_NAME=builder"
        ]
    );
    let binds = |key| -> Vec<String> {
        values(&d, key)
            .iter()
            .flat_map(|v| words(v, false))
            .map(|w| bind(&w))
            .collect()
    };
    assert_eq!(binds("BindPaths"), ["/srv/data"]);
    assert_eq!(binds("BindReadOnlyPaths"), ["/home/alice/projects"]);
    assert_eq!(
        values(&d, "ProtectHome"),
        ["tmpfs"],
        "a grant beneath /home"
    );
    assert_eq!(
        values(&d, "IPAddressAllow"),
        ["192.168.1.0/24 127.0.0.53/32"]
    );
    assert_eq!(
        values(&d, "CapabilityBoundingSet"),
        ["CAP_NET_BIND_SERVICE"]
    );
    assert_eq!(values(&d, "AmbientCapabilities"), ["CAP_NET_BIND_SERVICE"]);
    assert_eq!(
        values(&d, "LoadCredential"),
        [
            "config:/etc/kbi/config/builder/config",
            "api-token:/etc/kbi/credentials/builder/api-token"
        ]
    );
    assert_eq!(values(&d, "MemoryHigh"), ["1536M"]);
    assert_eq!(values(&d, "CPUQuota"), ["200%"]);
}

#[test]
fn every_unit_parses_and_template_specifiers_are_the_only_ones() {
    for (case, req) in cases() {
        for (name, text) in render(&req).unwrap() {
            for (_, key, value) in directives(&text) {
                let command = key == "ExecStart";
                words(&value, command);
                // CPUQuota= takes a plain percentage, not a specifier.
                if !command && !value.starts_with('"') && key != "CPUQuota" {
                    for (i, _) in value.match_indices('%') {
                        let next = value[i + 1..].chars().next();
                        assert!(
                            matches!(next, Some('i' | 'd')),
                            "{case}/{name}: {key}={value}"
                        );
                    }
                }
            }
        }
    }
}

// ── hostile values ───────────────────────────────────────────────────────────

/// Values that would change a unit if copied in as text.
fn hostile() -> Vec<String> {
    let mut v: Vec<String> = [
        "x\" \nExecStartPre=+/bin/sh",
        "%h/%u/%%/%",
        "$USER ${PATH} $$",
        "a\\b\\",
        "\"quoted\"",
        "'single'",
        "-ignore",
        "@argv0",
        "+privileged",
        "!nouser",
        "!!ambient",
        ":noenv",
        ";",
        "\\;",
        "#comment",
        "[Service]",
        "ExecStart=/bin/sh",
        "a:b:c",
        "trailing space ",
        " leading space",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    v.push("x".repeat(4096));
    v
}

fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

/// `value` as one path segment: no `/`, and at most 200 characters, so the
/// over-long value stays within the path limit, which is checked too.
fn segment(value: &str) -> String {
    value.replace('/', "_").chars().take(200).collect()
}

/// `value` as the last segment of an entry: [`segment`], without the quotes
/// and backslashes systemd refuses in an executable path.
fn entry_segment(value: &str) -> String {
    segment(value).replace(['\\', '"', '\''], "_")
}

/// The builder request with `value` in every field a request supplies as
/// free text.
fn builder_with(value: &str) -> Value {
    let mut req = cases()[4].1.clone();
    req["args"] = json!([value, value]);
    req["env"] = json!({"HOSTILE": value});
    req["entry"] = json!(format!("bin/{}", entry_segment(value)));
    req["paths"] = json!({
        "read_write": [format!("/srv/{}", segment(value))],
        "read_only": [format!("/home/alice/{}", segment(value))]
    });
    req
}

#[test]
fn hostile_values_stay_values_or_are_refused() {
    let baseline = render(&builder_with("plain")).unwrap();
    let keys = |files: &[(String, String)]| -> Vec<(String, String)> {
        directives(service(files))
            .into_iter()
            .map(|(s, k, _)| (s, k))
            .collect()
    };
    let base_keys = keys(&baseline);
    for value in hostile() {
        let req = builder_with(&value);
        let rendered = render(&req);
        // Entries and paths with "." or ".." segments, or empty ones, are
        // refused by the path grammar, re-checked before emission.
        let safe = segment(&value);
        let path_ok = !matches!(safe.as_str(), "" | "." | "..");
        if has_control(&value) || !path_ok {
            let reasons = rendered.expect_err(&format!("{value:?} is refused"));
            assert!(!reasons.is_empty());
            continue;
        }
        let files = rendered.unwrap_or_else(|e| panic!("{value:?}: {e:?}"));
        assert_eq!(keys(&files), base_keys, "{value:?} changed the directives");
        let d = directives(service(&files));
        let exec = words(&values(&d, "ExecStart")[0], true);
        assert_eq!(
            exec[0].rsplit('/').next().unwrap(),
            entry_segment(&value),
            "{value:?}"
        );
        assert_eq!(&exec[1..], [value.clone(), value.clone()], "{value:?}");
        let env: Vec<String> = values(&d, "Environment")
            .iter()
            .flat_map(|v| words(v, false))
            .filter(|w| w.starts_with("HOSTILE="))
            .collect();
        assert_eq!(env, [format!("HOSTILE={value}")], "{value:?}");
        let rw: Vec<String> = values(&d, "BindPaths")
            .iter()
            .flat_map(|v| words(v, false))
            .map(|w| bind(&w))
            .collect();
        assert_eq!(rw, [format!("/srv/{safe}")], "{value:?}");
    }
}

#[test]
fn control_characters_never_reach_a_unit() {
    for c in ['\n', '\r', '\t', '\u{0}', '\u{1b}', '\u{7f}', '\u{85}'] {
        let value = format!("a{c}b");
        let reasons = render(&builder_with(&value)).expect_err(&format!("{c:?}"));
        assert!(
            reasons[0].contains("control character"),
            "{c:?}: {reasons:?}"
        );
    }
}

#[test]
fn entries_systemd_could_not_execute_are_refused() {
    for entry in ["bin/a\\b", "bin/\"q\"", "bin/'s'"] {
        let mut req = cases()[0].1.clone();
        req["entry"] = json!(entry);
        let reasons = render(&req).unwrap_err();
        assert!(
            reasons[0].contains("quote or backslash"),
            "{entry}: {reasons:?}"
        );
    }
}

#[test]
fn http_local_waits_for_phase_8_and_only_unit_types_render() {
    let mut req = cases()[0].1.clone();
    req["transport"] = json!("http-local");
    let reasons = render(&req).unwrap_err();
    assert!(reasons[0].contains("Phase 8"), "{reasons:?}");
    let parsed: UnitRequest = parse(&cases()[0].1).unwrap();
    assert!(unit::render(&parsed, RequestType::Profile, &installed()).is_err());
}

#[test]
fn the_ring_2_package_and_hidden_directories() {
    let files = render(&cases()[6].1).unwrap(); // scanner
    let d = directives(service(&files));
    let all: BTreeMap<String, Vec<String>> = d.iter().fold(BTreeMap::new(), |mut m, (_, k, v)| {
        m.entry(k.clone()).or_default().push(v.clone());
        m
    });
    assert_eq!(all["TemporaryFileSystem"], ["/var:ro", "/srv:ro"]);
    assert_eq!(all["InaccessiblePaths"], ["/root /boot"]);
    assert_eq!(all["ProtectHome"], ["yes"]);
    let ro: Vec<String> = all["BindReadOnlyPaths"]
        .iter()
        .flat_map(|v| words(v, false))
        .collect();
    assert_eq!(
        ro,
        [
            "/var/lib/kbi/packages/scanner/5ca9000000000000000000000000000000000000000000000000000000000000",
            "/srv/reference",
            "/var/lib/scans"
        ]
    );
    // A grant beneath /root at Ring 2: ProtectHome=tmpfs already makes it an
    // empty tmpfs, so /root only leaves the inaccessible list.
    let mut req = cases()[6].1.clone();
    req["paths"] = json!({"read_only": ["/root/models"]});
    let d = directives(service(&render(&req).unwrap()));
    assert_eq!(values(&d, "ProtectHome"), ["tmpfs"]);
    assert_eq!(values(&d, "InaccessiblePaths"), ["/boot /srv"]);
    assert_eq!(values(&d, "TemporaryFileSystem"), ["/var:ro"]);
}

// ── systemd's own reading (manual) ───────────────────────────────────────────

fn busctl(args: &[&str]) -> Value {
    let out = std::process::Command::new("busctl")
        .args(["--user", "--json=short"])
        .args(args)
        .output()
        .expect("busctl");
    assert!(
        out.status.success(),
        "busctl {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn unit_property(path: &str, name: &str) -> Value {
    busctl(&[
        "get-property",
        "org.freedesktop.systemd1",
        path,
        "org.freedesktop.systemd1.Service",
        name,
    ])["data"]
        .clone()
}

/// Loads hostile renderings into the calling user's systemd manager and
/// reads back what systemd parsed, over D-Bus: the argv, the environment
/// and the bind paths must be exactly the request's values. It changes only
/// `$XDG_RUNTIME_DIR/systemd/user/`, and cleans up. Run by hand, where a user
/// manager is running (ADR-0008, verification needed):
///
/// ```sh
/// cargo test -p kbi-apply --test render -- --ignored
/// ```
#[test]
#[ignore = "needs a running systemd user manager"]
fn systemd_reads_hostile_values_back_exactly() {
    let runtime = std::env::var("XDG_RUNTIME_DIR").expect("XDG_RUNTIME_DIR");
    let dir = PathBuf::from(runtime).join("systemd/user");
    std::fs::create_dir_all(&dir).unwrap();
    /// Removes the probe units however the test ends.
    struct Cleanup(PathBuf, Vec<String>);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            for name in &self.1 {
                let _ = std::fs::remove_file(self.0.join(name));
            }
            let _ = std::process::Command::new("systemctl")
                .args(["--user", "daemon-reload"])
                .status();
        }
    }
    let mut cleanup = Cleanup(dir.clone(), Vec::new());
    let mut loaded = Vec::new();
    for (i, value) in hostile().into_iter().enumerate() {
        if has_control(&value) {
            continue;
        }
        let files = render(&builder_with(&value)).unwrap();
        let name = format!("kbi-render-roundtrip-{i}.service");
        std::fs::write(dir.join(&name), service(&files)).unwrap();
        cleanup.1.push(name.clone());
        loaded.push((name, value));
    }
    let reload = || {
        assert!(std::process::Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status()
            .unwrap()
            .success());
    };
    reload();
    let mut failures = Vec::new();
    for (name, value) in &loaded {
        let path = busctl(&[
            "call",
            "org.freedesktop.systemd1",
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
            "LoadUnit",
            "s",
            name,
        ])["data"][0]
            .as_str()
            .unwrap()
            .to_string();
        // argv as stored: `$$` is undone at exec time, like `$VAR`.
        let exec = &unit_property(&path, "ExecStart")[0];
        let Some(argv) = exec[1].as_array() else {
            failures.push(format!("{value:?}: systemd stored no ExecStart"));
            continue;
        };
        let argv: Vec<String> = argv
            .iter()
            .map(|a| a.as_str().unwrap().replace("$$", "$"))
            .collect();
        let entry = argv[0].rsplit('/').next().unwrap().to_string();
        if entry != entry_segment(value) || argv[1..] != [value.clone(), value.clone()] {
            failures.push(format!("{value:?}: argv {argv:?}"));
        }
        let env: Vec<String> = unit_property(&path, "Environment")
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e.as_str().unwrap().to_string())
            .filter(|e| e.starts_with("HOSTILE="))
            .collect();
        if env != [format!("HOSTILE={value}")] {
            failures.push(format!("{value:?}: environment {env:?}"));
        }
        let rw = unit_property(&path, "BindPaths");
        let src = rw[0][0].as_str().unwrap();
        let ro = unit_property(&path, "BindReadOnlyPaths");
        let home = ro[0][0].as_str().unwrap();
        if src != format!("/srv/{}", segment(value))
            || home != format!("/home/alice/{}", segment(value))
        {
            failures.push(format!("{value:?}: binds {src:?} {home:?}"));
        }
    }
    drop(cleanup);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        loaded.len() >= 20,
        "every hostile value without a control character was loaded"
    );
}
