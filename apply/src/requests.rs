//! Typed requests on the `units` socket (ADR-0008 d1 to d3; ADR-0020 d13;
//! architecture.md section 5), parsed strictly, with every field checked
//! against its own grammar. `spec/apply-request-schema.json` describes the
//! same shapes, and the package requests on the `admin` socket, whose types
//! are in [`crate::package`].
//!
//! Checks against the ring floor and the approval record are in
//! [`crate::checks`].

use std::collections::BTreeMap;
use std::net::IpAddr;

use serde::Deserialize;
use serde_json::Value;

// ── bounds ──────────────────────────────────────────────────────────────────

pub const MAX_LIST: usize = 64;
pub const MAX_STRING: usize = 4096;
pub const MAX_PATH: usize = 4096;
pub const MAX_ENTRY: usize = 255;
pub const MEMORY_MIN: u64 = 16 * 1024 * 1024;
pub const MEMORY_MAX: u64 = 1024 * 1024 * 1024 * 1024;
pub const TASKS_MAX: u32 = 65_536;
pub const CPU_MAX: u32 = 10_000;
pub const SESSIONS_MAX: u32 = 64;

/// Environment keys a request may never set (ADR-0008 d1): the loader, the
/// search path, identity, and everything systemd or KBI itself provides.
const ENV_DENIED: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "NOTIFY_SOCKET",
    "CREDENTIALS_DIRECTORY",
    "INVOCATION_ID",
    "JOURNAL_STREAM",
    "MAINPID",
    "RUNTIME_DIRECTORY",
    "STATE_DIRECTORY",
    "CACHE_DIRECTORY",
    "LOGS_DIRECTORY",
    "CONFIGURATION_DIRECTORY",
];
const ENV_DENIED_PREFIXES: &[&str] = &["LD_", "LISTEN_", "SYSTEMD_", "WATCHDOG_", "KBI_"];

/// Additional syscall groups a Ring 1 request may name. Closed and compiled
/// in (ADR-0008 d1); empty until a package needs one, which is a decision
/// for root (Phase 4 decisions log).
pub const SYSCALL_GROUPS: &[&str] = &[];

/// Capabilities a Ring 0 or Ring 1 request may name; never Ring 2 (ADR-0008 d1,
/// ADR-0028 d3).
pub const CAPABILITIES: &[&str] = &["CAP_NET_BIND_SERVICE"];

// ── shapes ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Transport {
    Socket,
    Stdio,
    HttpLocal,
    HttpRemote,
}

/// Ordered from least to most access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HomeAccess {
    None,
    ReadOnly,
    ReadWrite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Resolver {
    None,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub version: String,
    pub digest: String,
}

/// A proxied destination: `host:port`, or a private one with its approved
/// address range (ADR-0021 d9).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Host {
    Public(String),
    Private {
        host: String,
        port: u16,
        range: String,
    },
}

impl Host {
    /// `host:port`.
    pub fn endpoint(&self) -> String {
        match self {
            Host::Public(s) => s.clone(),
            Host::Private { host, port, .. } => format!("{host}:{port}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "mode", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Network {
    None,
    Direct {
        ranges: Vec<String>,
        ports: Vec<u16>,
        #[serde(default = "no_resolver")]
        resolver: Resolver,
    },
    Proxied {
        hosts: Vec<Host>,
    },
}

fn no_resolver() -> Resolver {
    Resolver::None
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Paths {
    #[serde(default)]
    pub read_only: Vec<String>,
    #[serde(default)]
    pub read_write: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// Bytes.
    pub memory: u64,
    pub tasks: u32,
    /// Percent of one CPU.
    pub cpu: u32,
}

/// A server's units: `unit` for a shared server, `per-agent-unit` for a
/// per-agent one (ADR-0008 d1; ADR-0020 d13).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnitRequest {
    #[serde(rename = "type")]
    pub kind: String,
    pub server: String,
    pub ring: u8,
    pub package: Package,
    pub transport: Transport,
    pub entry: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub credentials: Vec<String>,
    pub network: Network,
    #[serde(default)]
    pub paths: Paths,
    pub limits: Limits,
    #[serde(default)]
    pub syscalls: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub sessions: u32,
    /// `per-agent-unit` only.
    #[serde(default)]
    pub home_access: Option<HomeAccess>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SamplingTool {
    #[serde(default)]
    pub purpose: Option<String>,
    pub max_tokens: u32,
    pub max_rounds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileLimits {
    pub max_tokens_per_call: u32,
    pub max_rounds_per_invocation: u32,
    pub max_concurrent: u32,
    #[serde(default)]
    pub session_token_budget: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolUsePolicy {
    pub allowed_in_response: bool,
    pub scope: String,
    pub cross_service: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContentPolicy {
    pub system_prompt_allowed: bool,
    pub max_message_chars: u32,
}

/// A server's sampling and elicitation profile (architecture.md section 5).
/// The profile kbi-apply writes is this request without its `type`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileRequest {
    #[serde(rename = "type")]
    pub kind: String,
    pub server: String,
    pub ring: u8,
    pub sampling_enabled: bool,
    #[serde(default)]
    pub tools_with_sampling: BTreeMap<String, SamplingTool>,
    #[serde(default)]
    pub limits: Option<ProfileLimits>,
    #[serde(default)]
    pub tool_use_policy: Option<ToolUsePolicy>,
    #[serde(default)]
    pub content_policy: Option<ContentPolicy>,
    pub elicitation_enabled: bool,
    #[serde(default)]
    pub tools_with_elicitation: BTreeMap<String, Value>,
}

/// Parse a request body strictly: unknown fields are an error.
pub fn parse<T: for<'de> Deserialize<'de>>(body: &Value) -> Result<T, Vec<String>> {
    T::deserialize(body).map_err(|e| vec![format!("invalid request: {e}")])
}

// ── grammars ────────────────────────────────────────────────────────────────

/// A collector of reasons, so a request is rejected with all of them.
#[derive(Debug, Default)]
pub struct Reasons(pub Vec<String>);

impl Reasons {
    pub fn add(&mut self, reason: impl Into<String>) {
        self.0.push(reason.into());
    }

    pub fn check(&mut self, ok: bool, reason: impl FnOnce() -> String) {
        if !ok {
            self.0.push(reason());
        }
    }

    pub fn finish(self) -> Result<(), Vec<String>> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(self.0)
        }
    }
}

/// `sha256:` and 64 lowercase hex digits.
pub fn valid_digest(s: &str) -> bool {
    s.strip_prefix("sha256:")
        .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

pub fn valid_version(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-~".contains(&b))
}

/// Whether every `/`-separated segment is a plain name: no empty segment,
/// no `.` and no `..`. Checked on the text, because `Path::components`
/// silently drops a `.` in the middle of a path.
fn plain_segments(s: &str) -> bool {
    s.split('/')
        .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

/// An absolute path with no `.` or `..`, no empty segment and no trailing
/// slash.
pub fn valid_abs_path(s: &str) -> bool {
    s.len() <= MAX_PATH && (s == "/" || s.strip_prefix('/').is_some_and(plain_segments))
}

/// A relative path inside a package: no leading `/`, no `.` or `..`, and no
/// quote or backslash, which systemd refuses in an executable path.
pub fn valid_entry(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_ENTRY
        && !s.starts_with('/')
        && !s.contains(['\\', '"', '\''])
        && plain_segments(s)
}

pub fn valid_env_key(k: &str) -> bool {
    let mut chars = k.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_uppercase() || c == '_')
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && k.len() <= 128
}

pub fn env_key_denied(k: &str) -> bool {
    ENV_DENIED.contains(&k) || ENV_DENIED_PREFIXES.iter().any(|p| k.starts_with(p))
}

pub fn valid_credential(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// A tool name as the server knows it (MCP: 1 to 128 of `[A-Za-z0-9_.-]`).
pub fn valid_tool(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

/// A CIDR range, `address/prefix`.
pub fn parse_range(s: &str) -> Option<(IpAddr, u8)> {
    let (addr, prefix) = s.split_once('/')?;
    let addr: IpAddr = addr.parse().ok()?;
    let prefix: u8 = prefix.parse().ok()?;
    let max = if addr.is_ipv4() { 32 } else { 128 };
    (prefix <= max).then_some((addr, prefix))
}

fn bits(a: IpAddr) -> u128 {
    match a {
        IpAddr::V4(v) => u128::from(u32::from(v)) << 96,
        IpAddr::V6(v) => u128::from(v),
    }
}

/// Whether range `inner` lies within range `outer`. IPv4 addresses sit in
/// the top 32 bits of [`bits`], so the same prefix comparison serves both
/// families.
pub fn range_within(inner: &str, outer: &str) -> bool {
    let (Some((ia, ip)), Some((oa, op))) = (parse_range(inner), parse_range(outer)) else {
        return false;
    };
    if ia.is_ipv4() != oa.is_ipv4() || ip < op {
        return false;
    }
    if op == 0 {
        return true;
    }
    let keep = u128::MAX << (128 - u32::from(op));
    (bits(ia) & keep) == (bits(oa) & keep)
}

/// `host:port`, with a DNS name or address and a non-zero port.
pub fn valid_endpoint(s: &str) -> bool {
    let Some((host, port)) = s.rsplit_once(':') else {
        return false;
    };
    let port_ok = port.parse::<u16>().is_ok_and(|p| p != 0);
    let host_ok = !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    port_ok
        && (host_ok
            || host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<IpAddr>()
                .is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn grammars() {
        assert!(valid_digest(&format!("sha256:{}", "a".repeat(64))));
        assert!(!valid_digest(&format!("sha256:{}", "A".repeat(64))));
        assert!(!valid_digest("sha256:abc"));
        assert!(valid_version("2.1.0") && valid_version("1.0.0-rc.1+build"));
        assert!(!valid_version("") && !valid_version("1 0") && !valid_version("1/0"));
        for good in ["/srv/projects", "/", "/a/b.c"] {
            assert!(valid_abs_path(good), "{good}");
        }
        for bad in [
            "srv",
            "/srv/../etc",
            "/srv/./x",
            "/srv/.",
            "/srv/",
            "//srv",
            "/a//b",
            "",
        ] {
            assert!(!valid_abs_path(bad), "{bad}");
        }
        assert!(valid_entry("bin/server") && valid_entry("server.js"));
        for bad in [
            "", "/bin/x", "../x", "a/../b", "./x", "a/./b", "a/.", "a/", "a//b", "a\\b", "a\"b",
            "a'b",
        ] {
            assert!(!valid_entry(bad), "{bad}");
        }
        assert!(valid_env_key("DATABASE_URL") && valid_env_key("_X1"));
        assert!(!valid_env_key("lower") && !valid_env_key("1X") && !valid_env_key("A-B"));
        for denied in [
            "PATH",
            "LD_PRELOAD",
            "LISTEN_FDS",
            "SYSTEMD_EXEC_PID",
            "KBI_CONFIG",
            "HOME",
        ] {
            assert!(env_key_denied(denied), "{denied}");
        }
        assert!(!env_key_denied("DATABASE_URL"));
        assert!(
            valid_credential("api-token") && !valid_credential("API") && !valid_credential("a/b")
        );
        assert!(valid_tool("admin.tools.list") && !valid_tool("a b") && !valid_tool(""));
        assert!(
            valid_endpoint("github.com:443")
                && valid_endpoint("10.0.0.1:8443")
                && valid_endpoint("[::1]:80")
        );
        assert!(
            !valid_endpoint("github.com")
                && !valid_endpoint("github.com:0")
                && !valid_endpoint("a..b:80")
        );
    }

    #[test]
    fn ranges() {
        assert!(range_within("127.0.0.1/32", "127.0.0.0/8"));
        assert!(range_within("192.168.1.20/32", "192.168.1.0/24"));
        assert!(!range_within("192.168.2.1/32", "192.168.1.0/24"));
        assert!(
            !range_within("10.0.0.0/8", "10.0.0.0/16"),
            "wider than the approval"
        );
        assert!(range_within("10.1.0.0/16", "0.0.0.0/0"));
        assert!(range_within("::1/128", "::1/128"));
        assert!(range_within("fd00::1/128", "fd00::/8"));
        assert!(
            !range_within("::1/128", "127.0.0.1/32"),
            "families never mix"
        );
        assert!(parse_range("10.0.0.0/33").is_none() && parse_range("x/8").is_none());
    }

    #[test]
    fn requests_parse_strictly() {
        let unit = json!({
            "type": "unit", "server": "postgres", "ring": 1,
            "package": {"version": "2.1.0", "digest": format!("sha256:{}", "a".repeat(64))},
            "transport": "socket", "entry": "bin/server",
            "network": {"mode": "direct", "ranges": ["127.0.0.1/32"], "ports": [5432]},
            "limits": {"memory": 1073741824u64, "tasks": 64, "cpu": 50},
            "sessions": 4
        });
        let parsed: UnitRequest = parse(&unit).unwrap();
        assert_eq!(
            parsed.network,
            Network::Direct {
                ranges: vec!["127.0.0.1/32".into()],
                ports: vec![5432],
                resolver: Resolver::None
            }
        );
        let mut extra = unit.clone();
        extra["exec_start_pre"] = json!("/bin/sh -c evil");
        assert!(parse::<UnitRequest>(&extra).unwrap_err()[0].contains("unknown field"));
        let mut bad_net = unit.clone();
        bad_net["network"] = json!({"mode": "direct", "ranges": [], "ports": [], "extra": 1});
        assert!(parse::<UnitRequest>(&bad_net).is_err());
        let proxied: Network = serde_json::from_value(json!({"mode":"proxied","hosts":["github.com:443",{"host":"nas.local","port":8443,"range":"192.168.1.20/32"}]})).unwrap();
        let Network::Proxied { hosts } = proxied else {
            panic!()
        };
        assert_eq!(hosts[1].endpoint(), "nas.local:8443");
    }

    #[test]
    fn the_schema_examples_parse_and_cover_every_property() {
        let schema: Value =
            serde_json::from_str(include_str!("../../spec/apply-request-schema.json")).unwrap();
        let examples = schema["examples"].as_array().unwrap();
        for ex in examples {
            match ex["type"].as_str().unwrap() {
                "unit" | "per-agent-unit" => drop(parse::<UnitRequest>(ex).unwrap()),
                "profile" => drop(parse::<ProfileRequest>(ex).unwrap()),
                "stage-package" => drop(parse::<crate::package::StageRequest>(ex).unwrap()),
                "install-package" => drop(parse::<crate::package::InstallRequest>(ex).unwrap()),
                other => panic!("example of unknown type {other}"),
            }
        }
        let keys = |i: usize| -> Vec<String> {
            examples[i].as_object().unwrap().keys().cloned().collect()
        };
        let unit_keys: Vec<String> = keys(0).into_iter().chain(keys(1)).collect();
        for (def, have) in [
            ("server-unit", unit_keys),
            ("profile", keys(2)),
            ("stage-package", keys(3)),
            ("install-package", keys(4)),
        ] {
            for prop in schema["$defs"][def]["properties"]
                .as_object()
                .unwrap()
                .keys()
            {
                assert!(have.contains(prop), "the {def} examples do not show {prop}");
            }
        }
    }
}
