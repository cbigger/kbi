//! Checking a request against its grammar, the compiled-in ring floor and
//! the server's approval record (ADR-0008 d2, d4, d5; ADR-0005 d9;
//! ADR-0020 d6). A request that fails anything is rejected in full, with
//! every reason, and is never clamped.

use std::fs;
use std::path::{Path, PathBuf};

use kbi_apply_protocol::RequestType;

use crate::approval::{Approval, Instancing, NetworkMode};
use crate::layout::Layout;
use crate::requests::{
    env_key_denied, parse_range, range_within, valid_abs_path, valid_credential, valid_digest,
    valid_endpoint, valid_entry, valid_env_key, valid_tool, valid_version, HomeAccess, Host,
    Network, ProfileRequest, Reasons, Transport, UnitRequest, CAPABILITIES, CPU_MAX, MAX_LIST,
    MAX_STRING, MEMORY_MAX, MEMORY_MIN, SESSIONS_MAX, SYSCALL_GROUPS, TASKS_MAX,
};

/// Whether `path` is `root` or inside it, as text.
fn under(path: &str, root: &str) -> bool {
    path == root || root == "/" || path.starts_with(&format!("{root}/"))
}

/// The first symlink among `path` and its existing ancestors, if any.
pub fn symlink_component(path: &Path) -> Option<PathBuf> {
    let mut prefix = PathBuf::new();
    for part in path.components() {
        prefix.push(part);
        match fs::symlink_metadata(&prefix) {
            Ok(m) if m.file_type().is_symlink() => return Some(prefix),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

/// The request's grammar, independent of any record.
fn grammar(req: &UnitRequest, kind: RequestType, r: &mut Reasons) {
    r.check(req.kind == kind.name(), || {
        format!("type {:?} does not match {}", req.kind, kind.name())
    });
    if let Err(e) = kbi_names::validate_package_server_name(&req.server) {
        r.add(format!("server {:?}: {e}", req.server));
    }
    r.check(req.ring <= 2, || {
        format!("ring {} is not 0, 1 or 2", req.ring)
    });
    r.check(valid_version(&req.package.version), || {
        format!("package version {:?} is invalid", req.package.version)
    });
    r.check(valid_digest(&req.package.digest), || {
        "package digest must be sha256: and 64 lowercase hex digits".into()
    });
    r.check(valid_entry(&req.entry), || {
        format!(
            "entry {:?} must be a relative path inside the package",
            req.entry
        )
    });
    r.check(req.args.len() <= MAX_LIST, || {
        format!("more than {MAX_LIST} arguments")
    });
    for a in &req.args {
        r.check(a.len() <= MAX_STRING, || {
            format!("an argument is longer than {MAX_STRING} bytes")
        });
    }
    r.check(req.env.len() <= MAX_LIST, || {
        format!("more than {MAX_LIST} environment variables")
    });
    for (k, v) in &req.env {
        if !valid_env_key(k) {
            r.add(format!("environment key {k:?} must match [A-Z_][A-Z0-9_]*"));
        } else if env_key_denied(k) {
            r.add(format!("environment key {k} is reserved"));
        }
        r.check(v.len() <= MAX_STRING, || {
            format!("environment value for {k} is too long")
        });
    }
    r.check(req.credentials.len() <= 32, || {
        "more than 32 credentials".into()
    });
    for c in &req.credentials {
        r.check(valid_credential(c), || {
            format!("credential name {c:?} is invalid")
        });
    }
    match &req.network {
        Network::None => {}
        Network::Direct { ranges, ports, .. } => {
            r.check(ranges.len() <= MAX_LIST && ports.len() <= MAX_LIST, || {
                "too many ranges or ports".into()
            });
            for range in ranges {
                r.check(parse_range(range).is_some(), || {
                    format!("range {range:?} is not address/prefix")
                });
            }
            r.check(!ports.contains(&0), || "port 0 is not a port".into());
        }
        Network::Proxied { hosts } => {
            r.check(hosts.len() <= MAX_LIST, || {
                format!("more than {MAX_LIST} hosts")
            });
            for h in hosts {
                r.check(valid_endpoint(&h.endpoint()), || {
                    format!("host {:?} is not host:port", h.endpoint())
                });
                if let Host::Private { range, .. } = h {
                    r.check(parse_range(range).is_some(), || {
                        format!("range {range:?} is not address/prefix")
                    });
                }
            }
        }
    }
    let paths = req.paths.read_only.iter().chain(&req.paths.read_write);
    r.check(
        req.paths.read_only.len() <= MAX_LIST && req.paths.read_write.len() <= MAX_LIST,
        || "too many paths".into(),
    );
    for p in paths {
        r.check(valid_abs_path(p), || {
            format!("path {p:?} must be absolute and normalized")
        });
    }
    let l = &req.limits;
    r.check((MEMORY_MIN..=MEMORY_MAX).contains(&l.memory), || {
        format!(
            "memory {} is outside {MEMORY_MIN} to {MEMORY_MAX} bytes",
            l.memory
        )
    });
    r.check((1..=TASKS_MAX).contains(&l.tasks), || {
        format!("tasks {} is outside 1 to {TASKS_MAX}", l.tasks)
    });
    r.check((1..=CPU_MAX).contains(&l.cpu), || {
        format!("cpu {}% is outside 1 to {CPU_MAX}%", l.cpu)
    });
    for s in &req.syscalls {
        r.check(SYSCALL_GROUPS.contains(&s.as_str()), || {
            format!("syscall group {s} is not one kbi-apply allows")
        });
    }
    for c in &req.capabilities {
        r.check(CAPABILITIES.contains(&c.as_str()), || {
            format!("capability {c} is not one kbi-apply allows")
        });
    }
    r.check((1..=SESSIONS_MAX).contains(&req.sessions), || {
        format!("sessions {} is outside 1 to {SESSIONS_MAX}", req.sessions)
    });
    match kind {
        RequestType::PerAgentUnit => r.check(req.home_access.is_some(), || {
            "per-agent-unit needs home_access".into()
        }),
        _ => r.check(req.home_access.is_none(), || {
            "home_access is for per-agent-unit only".into()
        }),
    }
}

/// The compiled-in ring floor (ADR-0005 d9; ADR-0008 d1; ADR-0020 d6).
fn ring_floor(req: &UnitRequest, r: &mut Reasons) {
    if req.ring == 2 {
        r.check(matches!(req.network, Network::None), || {
            "Ring 2 has no network".into()
        });
        r.check(
            matches!(req.transport, Transport::Socket | Transport::Stdio),
            || "Ring 2 allows socket and stdio transports only".into(),
        );
        r.check(req.syscalls.is_empty(), || {
            "Ring 2 allows no additional syscall groups".into()
        });
        r.check(
            req.home_access.unwrap_or(HomeAccess::None) <= HomeAccess::ReadOnly,
            || "Ring 2 allows home access read-only at most".into(),
        );
        // Capabilities are refused at Ring 2 only (ADR-0028 d3).
        r.check(req.capabilities.is_empty(), || {
            "Ring 2 allows no capabilities".into()
        });
    }
}

/// Within the approval record (ADR-0008 d4, d5).
fn within_approval(req: &UnitRequest, kind: RequestType, a: &Approval, r: &mut Reasons) {
    r.check(req.package == a.package, || {
        format!(
            "package {} {} is not the approved {} {}",
            req.package.version, req.package.digest, a.package.version, a.package.digest
        )
    });
    r.check(req.ring == a.ring, || {
        format!("ring {} is not the approved ring {}", req.ring, a.ring)
    });
    r.check(req.transport == a.transport, || {
        format!(
            "transport {:?} is not the approved {:?}",
            req.transport, a.transport
        )
    });
    let wanted = if kind == RequestType::PerAgentUnit {
        Instancing::PerAgent
    } else {
        Instancing::Shared
    };
    r.check(a.instancing == wanted, || {
        format!(
            "the approval's instancing is {:?}; {} needs {wanted:?}",
            a.instancing,
            kind.name()
        )
    });
    let n = &a.network;
    match &req.network {
        Network::None => {}
        Network::Direct {
            ranges,
            ports,
            resolver,
        } => {
            r.check(n.mode == NetworkMode::Direct, || {
                format!("direct network is not approved (approved: {:?})", n.mode)
            });
            for range in ranges {
                r.check(
                    n.destinations.iter().any(|d| range_within(range, d)),
                    || format!("range {range} is not within an approved destination"),
                );
            }
            for p in ports {
                r.check(n.ports.contains(p), || format!("port {p} is not approved"));
            }
            r.check(*resolver <= n.resolver, || {
                "resolver: system is not approved".into()
            });
        }
        Network::Proxied { hosts } => {
            r.check(n.mode == NetworkMode::Proxied, || {
                format!("proxied network is not approved (approved: {:?})", n.mode)
            });
            for h in hosts {
                let endpoint = h.endpoint();
                let approved = n.hosts.iter().find(|ah| ah.endpoint() == endpoint);
                match (h, approved) {
                    (_, None) if n.auth_hosts.contains(&endpoint) => {}
                    (_, None) => r.add(format!("host {endpoint} is not approved")),
                    (Host::Public(_), Some(Host::Public(_))) => {}
                    (Host::Private { range, .. }, Some(Host::Private { range: ar, .. })) => {
                        r.check(range_within(range, ar), || {
                            format!("range {range} for {endpoint} is not within the approved {ar}")
                        });
                    }
                    (Host::Public(_), Some(Host::Private { .. })) => r.add(format!(
                        "host {endpoint} is approved as a private destination and needs its range"
                    )),
                    (Host::Private { .. }, Some(Host::Public(_))) => r.add(format!(
                        "host {endpoint} is not approved as a private destination"
                    )),
                }
            }
        }
    }
    let ap = &a.paths;
    for p in &req.paths.read_write {
        r.check(ap.read_write.iter().any(|g| under(p, g)), || {
            format!("read-write path {p} is not approved")
        });
    }
    for p in &req.paths.read_only {
        r.check(
            ap.read_only
                .iter()
                .chain(&ap.read_write)
                .any(|g| under(p, g)),
            || format!("read-only path {p} is not approved"),
        );
    }
    for c in &req.capabilities {
        r.check(a.capabilities.contains(c), || {
            format!("capability {c} is not approved")
        });
    }
    match a.memory() {
        Some(max) => r.check(req.limits.memory <= max, || {
            format!(
                "memory {} exceeds the approved {}",
                req.limits.memory, a.limits.memory
            )
        }),
        None => r.add(format!(
            "the approval's memory limit {:?} is invalid",
            a.limits.memory
        )),
    }
    r.check(req.limits.tasks <= a.limits.tasks, || {
        format!(
            "tasks {} exceeds the approved {}",
            req.limits.tasks, a.limits.tasks
        )
    });
    match a.cpu() {
        Some(max) => r.check(req.limits.cpu <= max, || {
            format!(
                "cpu {}% exceeds the approved {}",
                req.limits.cpu, a.limits.cpu_quota
            )
        }),
        None => r.add(format!(
            "the approval's cpu_quota {:?} is invalid",
            a.limits.cpu_quota
        )),
    }
    r.check(req.sessions <= a.max_sessions, || {
        format!(
            "sessions {} exceeds the approved {}",
            req.sessions, a.max_sessions
        )
    });
    if let Some(home) = req.home_access {
        r.check(home <= a.home_access, || {
            format!(
                "home access {home:?} exceeds the approved {:?}",
                a.home_access
            )
        });
    }
}

/// What the request names on the host: no symlink along a granted path, and
/// an entry that is a regular file inside the installed package.
fn host_state(req: &UnitRequest, layout: &Layout, r: &mut Reasons) {
    for p in req.paths.read_only.iter().chain(&req.paths.read_write) {
        if let Some(link) = symlink_component(Path::new(p)) {
            r.add(format!(
                "path {p} goes through the symlink {}",
                link.display()
            ));
        }
    }
    let package = layout.package_dir(&req.server, &req.package.digest);
    let entry = package.join(&req.entry);
    match fs::symlink_metadata(&entry) {
        Ok(m) if m.file_type().is_file() => {
            if let Some(link) = symlink_component(&entry) {
                if link.starts_with(&package) {
                    r.add(format!(
                        "entry {} goes through a symlink inside the package",
                        req.entry
                    ));
                }
            }
        }
        Ok(_) => r.add(format!("entry {} is not a regular file", req.entry)),
        Err(_) => r.add(format!(
            "entry {} is not in the installed package {}",
            req.entry,
            package.display()
        )),
    }
}

/// Check a `unit` or `per-agent-unit` request completely.
pub fn check_unit(
    req: &UnitRequest,
    kind: RequestType,
    approval: &Approval,
    layout: &Layout,
) -> Result<(), Vec<String>> {
    let mut r = Reasons::default();
    grammar(req, kind, &mut r);
    ring_floor(req, &mut r);
    within_approval(req, kind, approval, &mut r);
    // Host state is only meaningful for a request that is otherwise sound.
    if r.0.is_empty() {
        host_state(req, layout, &mut r);
    }
    r.finish()
}

/// Check a `profile` request against the approval's sampling and
/// elicitation scope (ADR-0010 d17; architecture.md section 5).
pub fn check_profile(req: &ProfileRequest, a: &Approval) -> Result<(), Vec<String>> {
    let mut r = Reasons::default();
    r.check(req.kind == RequestType::Profile.name(), || {
        format!("type {:?} is not profile", req.kind)
    });
    if let Err(e) = kbi_names::validate_package_server_name(&req.server) {
        r.add(format!("server {:?}: {e}", req.server));
    }
    r.check(req.ring == a.ring, || {
        format!("ring {} is not the approved ring {}", req.ring, a.ring)
    });
    r.check(!req.sampling_enabled || a.sampling.enabled, || {
        "sampling is not approved".into()
    });
    for (tool, t) in &req.tools_with_sampling {
        r.check(valid_tool(tool), || {
            format!("tool name {tool:?} is invalid")
        });
        match a.sampling.tools.get(tool) {
            None => r.add(format!("sampling for tool {tool} is not approved")),
            Some(at) => {
                r.check(t.max_tokens <= at.max_tokens, || {
                    format!(
                        "{tool}: max_tokens {} exceeds the approved {}",
                        t.max_tokens, at.max_tokens
                    )
                });
                r.check(t.max_rounds <= at.max_rounds, || {
                    format!(
                        "{tool}: max_rounds {} exceeds the approved {}",
                        t.max_rounds, at.max_rounds
                    )
                });
            }
        }
        if let Some(p) = &t.purpose {
            r.check(p.chars().count() <= 512, || {
                format!("{tool}: purpose is longer than 512 characters")
            });
        }
    }
    if let Some(l) = &req.limits {
        let tokens = a
            .sampling
            .tools
            .values()
            .map(|t| t.max_tokens)
            .max()
            .unwrap_or(0);
        let rounds = a
            .sampling
            .tools
            .values()
            .map(|t| t.max_rounds)
            .max()
            .unwrap_or(0);
        r.check(l.max_tokens_per_call <= tokens, || {
            format!(
                "max_tokens_per_call {} exceeds the largest approved {tokens}",
                l.max_tokens_per_call
            )
        });
        r.check(l.max_rounds_per_invocation <= rounds, || {
            format!(
                "max_rounds_per_invocation {} exceeds the largest approved {rounds}",
                l.max_rounds_per_invocation
            )
        });
        r.check((1..=16).contains(&l.max_concurrent), || {
            format!("max_concurrent {} is outside 1 to 16", l.max_concurrent)
        });
    }
    if let Some(p) = &req.tool_use_policy {
        // Fixed by design: tools in sampling belong to the server (ADR-0018 d11).
        r.check(p.scope == "own_only", || {
            format!("tool_use_policy.scope must be own_only, not {:?}", p.scope)
        });
        r.check(p.cross_service == "never", || {
            format!(
                "tool_use_policy.cross_service must be never, not {:?}",
                p.cross_service
            )
        });
    }
    if let Some(c) = &req.content_policy {
        r.check((1..=1_000_000).contains(&c.max_message_chars), || {
            "content_policy.max_message_chars is outside 1 to 1000000".into()
        });
    }
    r.check(!req.elicitation_enabled || a.elicitation.enabled, || {
        "elicitation is not approved".into()
    });
    for tool in req.tools_with_elicitation.keys() {
        r.check(a.elicitation.tools.contains_key(tool), || {
            format!("elicitation for tool {tool} is not approved")
        });
    }
    r.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::approval::tests::POSTGRES;
    use crate::requests::parse;
    use serde_json::{json, Value};

    const DIGEST: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn approval(edit: &dyn Fn(&str) -> String) -> Approval {
        serde_yaml::from_str(&edit(POSTGRES)).unwrap()
    }

    fn unit() -> Value {
        json!({
            "type": "unit", "server": "postgres", "ring": 1,
            "package": {"version": "2.1.0", "digest": DIGEST},
            "transport": "socket", "entry": "bin/server",
            "network": {"mode": "direct", "ranges": ["127.0.0.1/32"], "ports": [5432]},
            "limits": {"memory": 536870912u64, "tasks": 32, "cpu": 25},
            "sessions": 4
        })
    }

    /// A layout root whose installed postgres package holds `bin/server`,
    /// in the package directory named by the digest's hex part.
    fn packages() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let bin = Layout::under(dir.path())
            .package_dir("postgres", DIGEST)
            .join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("server"), "#!/bin/sh\n").unwrap();
        dir
    }

    fn check(body: &Value, a: &Approval, root: &Path) -> Result<(), Vec<String>> {
        let kind = RequestType::parse(body["type"].as_str().unwrap()).unwrap();
        let req: UnitRequest = parse(body)?;
        check_unit(&req, kind, a, &Layout::under(root))
    }

    fn reasons(body: Value, a: &Approval, pkgs: &Path) -> Vec<String> {
        check(&body, a, pkgs).expect_err("rejected")
    }

    /// `v` with the field at `pointer` set, creating a top-level field.
    fn with(mut v: Value, pointer: &str, new: Value) -> Value {
        match v.pointer_mut(pointer) {
            Some(slot) => *slot = new,
            None => {
                v[pointer.trim_start_matches('/')] = new;
            }
        }
        v
    }

    #[test]
    fn a_request_within_its_approval_passes() {
        let p = packages();
        let a = approval(&|s| s.to_string());
        check(&unit(), &a, p.path()).unwrap();
    }

    #[test]
    fn anything_beyond_the_approval_is_rejected_with_every_reason() {
        let p = packages();
        let a = approval(&|s| s.to_string());
        let mut wide = unit();
        wide["ring"] = json!(0);
        wide["network"] =
            json!({"mode":"direct","ranges":["10.0.0.0/8"],"ports":[5432, 22],"resolver":"system"});
        wide["limits"] = json!({"memory": 4294967296u64, "tasks": 128, "cpu": 100});
        wide["sessions"] = json!(8);
        wide["paths"] = json!({"read_write":["/srv/data"]});
        let r = reasons(wide, &a, p.path());
        for needle in [
            "ring 0 is not the approved ring 1",
            "range 10.0.0.0/8 is not within an approved destination",
            "port 22 is not approved",
            "resolver: system is not approved",
            "memory 4294967296 exceeds",
            "tasks 128 exceeds",
            "cpu 100% exceeds",
            "sessions 8 exceeds",
            "read-write path /srv/data is not approved",
        ] {
            assert!(
                r.iter().any(|x| x.contains(needle)),
                "missing {needle:?} in {r:#?}"
            );
        }
    }

    #[test]
    fn the_package_must_be_the_approved_one_and_installed() {
        let p = packages();
        let a = approval(&|s| s.to_string());
        let other = format!("sha256:{}", "b".repeat(64));
        let r = reasons(with(unit(), "/package/digest", json!(other)), &a, p.path());
        assert!(r[0].contains("is not the approved"), "{r:?}");
        let r = reasons(with(unit(), "/entry", json!("bin/missing")), &a, p.path());
        assert!(r[0].contains("is not in the installed package"), "{r:?}");
        std::os::unix::fs::symlink(
            "/bin/sh",
            Layout::under(p.path())
                .package_dir("postgres", DIGEST)
                .join("bin/link"),
        )
        .unwrap();
        assert!(
            !Layout::under(p.path())
                .package_dir("postgres", DIGEST)
                .to_string_lossy()
                .contains(':'),
            "named by the hex part alone"
        );
        let r = reasons(with(unit(), "/entry", json!("bin/link")), &a, p.path());
        assert!(r[0].contains("not a regular file"), "{r:?}");
    }

    #[test]
    fn grammar_and_reserved_fields() {
        let p = packages();
        let a = approval(&|s| s.to_string());
        let mut bad = unit();
        bad["server"] = json!("core-fs");
        bad["entry"] = json!("../../bin/sh");
        bad["env"] =
            json!({"LD_PRELOAD": "/tmp/evil.so", "lower": "x", "KBI_CONFIG": "/etc/shadow"});
        bad["credentials"] = json!(["Bad Name"]);
        bad["capabilities"] = json!(["CAP_SYS_ADMIN"]);
        bad["syscalls"] = json!(["@privileged"]);
        bad["home_access"] = json!("read-only");
        let r = reasons(bad, &a, p.path());
        for needle in [
            "server \"core-fs\"",
            "entry \"../../bin/sh\"",
            "environment key LD_PRELOAD is reserved",
            "environment key KBI_CONFIG is reserved",
            "environment key \"lower\"",
            "credential name \"Bad Name\"",
            "capability CAP_SYS_ADMIN is not one kbi-apply allows",
            "syscall group @privileged",
            "home_access is for per-agent-unit only",
        ] {
            assert!(
                r.iter().any(|x| x.contains(needle)),
                "missing {needle:?} in {r:#?}"
            );
        }
    }

    #[test]
    fn the_ring_2_floor_holds_whatever_the_approval_says() {
        let p = packages();
        // Even an approval that lists the network cannot give Ring 2 one.
        let a = approval(&|s| {
            s.replace("ring: 1", "ring: 2")
                .replace("transport: socket", "transport: http-local")
        });
        let mut req = unit();
        req["ring"] = json!(2);
        req["transport"] = json!("http-local");
        let r = reasons(req, &a, p.path());
        assert!(r.iter().any(|x| x == "Ring 2 has no network"), "{r:?}");
        assert!(r.iter().any(|x| x.contains("socket and stdio")), "{r:?}");
    }

    #[test]
    fn capabilities_are_refused_at_ring_2_only() {
        let p = packages();
        let with_cap = |ring: u8| {
            let mut req = unit();
            req["ring"] = json!(ring);
            req["capabilities"] = json!(["CAP_NET_BIND_SERVICE"]);
            if ring == 2 {
                req["network"] = json!({"mode": "none"});
            }
            req
        };
        for ring in [0, 1] {
            let a = approval(&|s| {
                s.replace("ring: 1", &format!("ring: {ring}"))
                    .replace("capabilities: []", "capabilities: [CAP_NET_BIND_SERVICE]")
            });
            check(&with_cap(ring), &a, p.path()).unwrap_or_else(|r| panic!("ring {ring}: {r:?}"));
        }
        let a = approval(&|s| {
            s.replace("ring: 1", "ring: 2")
                .replace("capabilities: []", "capabilities: [CAP_NET_BIND_SERVICE]")
        });
        let r = reasons(with_cap(2), &a, p.path());
        assert!(
            r.iter().any(|x| x == "Ring 2 allows no capabilities"),
            "{r:?}"
        );
        let r = reasons(with_cap(1), &approval(&|s| s.to_string()), p.path());
        assert!(
            r.iter()
                .any(|x| x.contains("capability CAP_NET_BIND_SERVICE is not approved")),
            "still within the approval: {r:?}"
        );
    }

    #[test]
    fn instancing_and_home_access() {
        let p = packages();
        let shared = approval(&|s| s.to_string());
        let mut per_agent = unit();
        per_agent["type"] = json!("per-agent-unit");
        per_agent["home_access"] = json!("read-only");
        let r = reasons(per_agent.clone(), &shared, p.path());
        assert!(r.iter().any(|x| x.contains("instancing")), "{r:?}");
        let approved = approval(&|s| {
            s.replace("instancing: shared", "instancing: per-agent")
                .replace("home_access: none", "home_access: read-only")
        });
        check(&per_agent, &approved, p.path()).unwrap();
        let r = reasons(
            with(per_agent, "/home_access", json!("read-write")),
            &approved,
            p.path(),
        );
        assert!(
            r.iter()
                .any(|x| x.contains("home access ReadWrite exceeds")),
            "{r:?}"
        );
    }

    #[test]
    fn proxied_hosts_and_private_ranges() {
        let p = packages();
        let a = approval(&|s| {
            s.replace("mode: direct", "mode: proxied").replace(
                "\n  hosts: []",
                "\n  hosts: [\"api.example.com:443\", {host: nas.local, port: 8443, range: 192.168.1.0/24}]",
            ).replace("auth_hosts: []", "auth_hosts: [\"login.example.com:443\"]")
        });
        let req = |hosts: Value| with(unit(), "/network", json!({"mode":"proxied","hosts":hosts}));
        check(&req(json!(["api.example.com:443", "login.example.com:443", {"host":"nas.local","port":8443,"range":"192.168.1.20/32"}])), &a, p.path()).unwrap();
        let r = reasons(
            req(
                json!(["evil.example.com:443", "nas.local:8443", {"host":"nas.local","port":8443,"range":"192.168.0.0/16"}]),
            ),
            &a,
            p.path(),
        );
        for needle in [
            "evil.example.com:443 is not approved",
            "needs its range",
            "is not within the approved 192.168.1.0/24",
        ] {
            assert!(
                r.iter().any(|x| x.contains(needle)),
                "missing {needle:?} in {r:#?}"
            );
        }
    }

    #[test]
    fn paths_must_be_approved_and_free_of_symlinks() {
        let p = packages();
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        fs::create_dir(&data).unwrap();
        std::os::unix::fs::symlink(&data, root.path().join("link")).unwrap();
        let rw = root.path().to_str().unwrap().to_string();
        let a = approval(&|s| s.replace("read_write: []", &format!("read_write: [\"{rw}\"]")));
        let ok = with(
            unit(),
            "/paths",
            json!({"read_write":[format!("{rw}/data")], "read_only":[format!("{rw}/data/sub")]}),
        );
        check(&ok, &a, p.path()).unwrap();
        let r = reasons(
            with(
                unit(),
                "/paths",
                json!({"read_write":[format!("{rw}/link/x")]}),
            ),
            &a,
            p.path(),
        );
        assert!(r[0].contains("goes through the symlink"), "{r:?}");
        let r = reasons(
            with(unit(), "/paths", json!({"read_write":[format!("{rw}x")]})),
            &a,
            p.path(),
        );
        assert!(
            r[0].contains("is not approved"),
            "a sibling with the same prefix is not inside: {r:?}"
        );
    }

    #[test]
    fn profiles_stay_within_the_approved_scope() {
        let a = approval(&|s| s.to_string());
        let good: ProfileRequest = parse(&json!({
            "type": "profile", "server": "postgres", "ring": 1, "sampling_enabled": true,
            "tools_with_sampling": {"analyze": {"purpose": "Interpret query results", "max_tokens": 2000, "max_rounds": 3}},
            "limits": {"max_tokens_per_call": 2000, "max_rounds_per_invocation": 3, "max_concurrent": 1},
            "tool_use_policy": {"allowed_in_response": false, "scope": "own_only", "cross_service": "never"},
            "content_policy": {"system_prompt_allowed": true, "max_message_chars": 10000},
            "elicitation_enabled": false
        })).unwrap();
        check_profile(&good, &a).unwrap();
        let bad: ProfileRequest = parse(&json!({
            "type": "profile", "server": "postgres", "ring": 1, "sampling_enabled": true,
            "tools_with_sampling": {"analyze": {"max_tokens": 9000, "max_rounds": 3}, "drop": {"max_tokens": 1, "max_rounds": 1}},
            "tool_use_policy": {"allowed_in_response": true, "scope": "any", "cross_service": "always"},
            "elicitation_enabled": true, "tools_with_elicitation": {"analyze": {}}
        })).unwrap();
        let r = check_profile(&bad, &a).unwrap_err();
        for needle in [
            "analyze: max_tokens 9000 exceeds",
            "sampling for tool drop is not approved",
            "scope must be own_only",
            "cross_service must be never",
            "elicitation is not approved",
            "elicitation for tool analyze",
        ] {
            assert!(
                r.iter().any(|x| x.contains(needle)),
                "missing {needle:?} in {r:#?}"
            );
        }
    }
}
