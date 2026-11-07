//! Manifest validation. Rules come from architecture.md section 4 and the
//! ADRs cited inline. Validation rejects; it never rewrites a manifest.

use std::collections::HashSet;
use std::net::IpAddr;

use crate::{
    AuthType, HomeAccess, HttpMode, Instancing, Manifest, ManifestError, NetworkMode, Resolver,
    RuntimeType, Transport,
};

type Result<T> = std::result::Result<T, ManifestError>;

fn invalid<T>(field: impl Into<String>, reason: impl Into<String>) -> Result<T> {
    Err(ManifestError::invalid(field, reason))
}

/// Validate a parsed manifest.
pub fn validate(m: &Manifest) -> Result<()> {
    if let Err(e) = kbi_names::validate_package_server_name(&m.name) {
        return invalid("name", e.to_string());
    }
    check_text("version", &m.version, 64)?;
    if m.description.trim().is_empty() {
        return invalid("description", "is required");
    }

    // Trust first, so an endpoint check never masks a malformed network section.
    validate_trust(m)?;
    validate_runtime(m)?;
    validate_auth(m)?;
    if m.mcp.protocol_version.trim().is_empty() {
        return invalid("mcp.protocol_version", "must not be empty");
    }
    validate_tools_and_scopes(m)?;
    validate_resources(m)?;
    validate_config(m)?;
    Ok(())
}

fn validate_runtime(m: &Manifest) -> Result<()> {
    let rt = &m.runtime;

    match (rt.runtime_type, &rt.entry) {
        (RuntimeType::Remote, Some(_)) => {
            return invalid("runtime.entry", "must be omitted for type remote")
        }
        (RuntimeType::Remote, None) => {}
        (_, None) => return invalid("runtime.entry", "is required"),
        (_, Some(entry)) => check_relative_path("runtime.entry", entry)?,
    }
    if rt.node_version.is_some() && rt.runtime_type != RuntimeType::Node {
        return invalid("runtime.node_version", "is only valid for type node");
    }
    if rt.python_version.is_some() && rt.runtime_type != RuntimeType::Python {
        return invalid("runtime.python_version", "is only valid for type python");
    }

    match (rt.transport, &rt.http) {
        (Transport::Http, None) => {
            return invalid("runtime.http", "is required for transport http")
        }
        (Transport::Http, Some(_)) => {}
        (_, Some(_)) => return invalid("runtime.http", "is only valid for transport http"),
        (_, None) => {}
    }

    if rt.runtime_type == RuntimeType::Remote
        && !(rt.transport == Transport::Http
            && rt.http.as_ref().map(|h| h.mode) == Some(HttpMode::Remote))
    {
        return invalid(
            "runtime.type",
            "remote requires transport http with mode remote",
        );
    }

    if let Some(http) = &rt.http {
        match http.mode {
            HttpMode::Remote => {
                if rt.runtime_type != RuntimeType::Remote {
                    return invalid("runtime.http.mode", "remote requires runtime type remote");
                }
                let Some(endpoint) = &http.endpoint else {
                    return invalid("runtime.http.endpoint", "is required for mode remote");
                };
                validate_endpoint(m, endpoint)?;
                if http.local_port.is_some() || http.path.is_some() {
                    return invalid(
                        "runtime.http",
                        "local_port and path are only valid for mode local",
                    );
                }
            }
            HttpMode::Local => {
                if http.endpoint.is_some() {
                    return invalid("runtime.http.endpoint", "is only valid for mode remote");
                }
                match http.local_port {
                    Some(p) if p != 0 => {}
                    _ => return invalid("runtime.http.local_port", "is required for mode local"),
                }
                if let Some(path) = &http.path {
                    if !path.starts_with('/') || has_control(path) {
                        return invalid("runtime.http.path", "must be an absolute URL path");
                    }
                }
            }
        }
    }
    Ok(())
}

/// Remote endpoints: https uses proxied mode and must be in `hosts`; plain
/// http uses direct mode (ADR-0016 d9, d10).
fn validate_endpoint(m: &Manifest, endpoint: &str) -> Result<()> {
    let field = "runtime.http.endpoint";
    if has_control(endpoint) || endpoint.contains(char::is_whitespace) {
        return invalid(field, "contains invalid characters");
    }
    let (https, rest) = if let Some(r) = endpoint.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = endpoint.strip_prefix("http://") {
        (false, r)
    } else {
        return invalid(field, "must be an https:// or http:// URL");
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return invalid(field, "must name a host, without user information");
    }
    let host_port = if has_port(authority) {
        authority.to_string()
    } else {
        format!("{authority}:{}", if https { 443 } else { 80 })
    };
    check_host_port(field, &host_port)?;

    let net = &m.trust.network;
    if https {
        if net.mode != NetworkMode::Proxied {
            return invalid(
                field,
                "an https endpoint requires trust.network.mode proxied",
            );
        }
        if !net.hosts.iter().any(|h| h.eq_ignore_ascii_case(&host_port)) {
            return invalid(
                field,
                format!("{host_port} must be listed in trust.network.hosts"),
            );
        }
    } else if net.mode != NetworkMode::Direct {
        return invalid(
            field,
            "a plain http endpoint requires trust.network.mode direct",
        );
    }
    Ok(())
}

fn validate_trust(m: &Manifest) -> Result<()> {
    let t = &m.trust;
    match t.minimum_ring {
        1 | 2 => {}
        0 => {
            return invalid(
                "trust.minimum_ring",
                "Ring 0 can only be granted by root in the approval record",
            )
        }
        _ => return invalid("trust.minimum_ring", "must be 1 or 2"),
    }

    let net = &t.network;
    match net.mode {
        NetworkMode::None => {
            if !net.destinations.is_empty() || !net.hosts.is_empty() || !net.ports.is_empty() {
                return invalid(
                    "trust.network",
                    "mode none takes no destinations, hosts or ports",
                );
            }
        }
        NetworkMode::Direct => {
            if net.destinations.is_empty() {
                return invalid(
                    "trust.network.destinations",
                    "direct mode requires at least one range",
                );
            }
            for d in &net.destinations {
                check_cidr("trust.network.destinations", d)?;
            }
            if !net.hosts.is_empty() {
                return invalid("trust.network.hosts", "is only valid for proxied mode");
            }
        }
        NetworkMode::Proxied => {
            if net.hosts.is_empty() {
                return invalid(
                    "trust.network.hosts",
                    "proxied mode requires at least one host:port",
                );
            }
            for h in &net.hosts {
                check_host_port("trust.network.hosts", h)?;
            }
            if !net.destinations.is_empty() {
                return invalid(
                    "trust.network.destinations",
                    "is only valid for direct mode",
                );
            }
        }
    }
    if net.resolver == Resolver::System && net.mode != NetworkMode::Direct {
        return invalid("trust.network.resolver", "is only valid for direct mode");
    }
    for p in &net.protocols {
        if !matches!(p.as_str(), "tcp" | "udp") {
            return invalid("trust.network.protocols", format!("unknown protocol {p:?}"));
        }
    }

    for c in &t.capabilities {
        let ok = c.len() > 4
            && c.starts_with("CAP_")
            && c[4..]
                .chars()
                .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_');
        if !ok {
            return invalid(
                "trust.capabilities",
                format!("{c:?} is not a capability name"),
            );
        }
    }
    for s in &t.syscall_extras {
        let ok = s.len() > 1
            && s.starts_with('@')
            && s[1..]
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch == '-');
        if !ok {
            return invalid(
                "trust.syscall_extras",
                format!("{s:?} is not a syscall group"),
            );
        }
    }
    for p in &t.filesystem.extra_read_paths {
        check_absolute_path("trust.filesystem.extra_read_paths", p)?;
    }
    for p in &t.filesystem.extra_write_paths {
        check_absolute_path("trust.filesystem.extra_write_paths", p)?;
    }

    if t.home_access != HomeAccess::None && m.runtime.instancing != Instancing::PerAgent {
        return invalid(
            "trust.home_access",
            "is only valid with runtime.instancing per-agent",
        );
    }

    if t.minimum_ring == 2 {
        // ADR-0005 d9, ADR-0020 d12.
        if net.mode != NetworkMode::None {
            return invalid("trust.network.mode", "Ring 2 servers have no network");
        }
        if !t.capabilities.is_empty() {
            return invalid("trust.capabilities", "Ring 2 servers have no capabilities");
        }
        if !matches!(m.runtime.transport, Transport::Socket | Transport::Stdio) {
            return invalid("runtime.transport", "Ring 2 allows only socket and stdio");
        }
        if t.home_access == HomeAccess::ReadWrite {
            return invalid("trust.home_access", "Ring 2 allows only none or read-only");
        }
    }
    Ok(())
}

fn validate_auth(m: &Manifest) -> Result<()> {
    match (m.auth.auth_type, &m.auth.credential) {
        (AuthType::None, Some(_)) => {
            invalid("auth.credential", "requires auth.type bearer or oauth")
        }
        (AuthType::None, None) => Ok(()),
        (_, None) => invalid("auth.credential", "is required for bearer and oauth"),
        (_, Some(c)) => {
            let ok = !c.is_empty()
                && c.len() <= 64
                && c.chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
                && !c.starts_with('.');
            if ok {
                Ok(())
            } else {
                invalid("auth.credential", "must be a simple file name")
            }
        }
    }
}

fn validate_tools_and_scopes(m: &Manifest) -> Result<()> {
    let mut seen = HashSet::new();
    for t in &m.tools {
        check_text("tools.name", &t.name, 128)?;
        if !seen.insert(t.name.as_str()) {
            return invalid("tools.name", format!("duplicate tool {:?}", t.name));
        }
    }
    let mut seen = HashSet::new();
    for p in &m.prompts {
        check_text("prompts.name", &p.name, 128)?;
        if !seen.insert(p.name.as_str()) {
            return invalid("prompts.name", format!("duplicate prompt {:?}", p.name));
        }
    }

    let declared: Vec<&str> = m
        .sampling
        .iter()
        .flat_map(|s| s.tools_requiring_sampling.iter().map(String::as_str))
        .collect();
    check_scope(m, "sampling.tools_requiring_sampling", &declared, |t| {
        t.sampling
    })?;
    let declared: Vec<&str> = m
        .elicitation
        .iter()
        .flat_map(|e| e.tools_requiring_elicitation.iter().map(String::as_str))
        .collect();
    check_scope(
        m,
        "elicitation.tools_requiring_elicitation",
        &declared,
        |t| t.elicitation,
    )?;
    Ok(())
}

/// Every listed tool must be declared with the flag, and every flagged tool listed.
fn check_scope(
    m: &Manifest,
    field: &str,
    listed: &[&str],
    flag: impl Fn(&crate::ToolDecl) -> bool,
) -> Result<()> {
    for name in listed {
        if !m.tools.iter().any(|t| t.name == *name && flag(t)) {
            return invalid(
                field,
                format!("{name:?} is not a declared tool with the matching flag"),
            );
        }
    }
    for t in m.tools.iter().filter(|t| flag(t)) {
        if !listed.contains(&t.name.as_str()) {
            return invalid(
                field,
                format!("tool {:?} is flagged but not listed", t.name),
            );
        }
    }
    Ok(())
}

fn validate_resources(m: &Manifest) -> Result<()> {
    for r in &m.resources {
        if r.uri.is_empty() || has_control(&r.uri) {
            return invalid(
                "resources.uri",
                "must be a non-empty URI without control characters",
            );
        }
    }
    let skill_prefix = format!("skill://{}/", m.name);
    if !m.resources.iter().any(|r| r.uri.starts_with(&skill_prefix)) {
        return invalid(
            "resources",
            format!("a {skill_prefix}SKILL.md resource is required"),
        );
    }
    Ok(())
}

fn validate_config(m: &Manifest) -> Result<()> {
    let mut seen = HashSet::new();
    for c in &m.config {
        let k = c.key.as_str();
        let ok = !k.is_empty()
            && k.chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_uppercase() || ch == '_')
            && k.chars()
                .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_');
        if !ok {
            return invalid("config.key", format!("{k:?} must match [A-Z_][A-Z0-9_]*"));
        }
        if !seen.insert(k) {
            return invalid("config.key", format!("duplicate key {k:?}"));
        }
        if c.secret && c.default.is_some() {
            return invalid(
                "config.default",
                format!("secret key {k:?} cannot have a default"),
            );
        }
    }
    Ok(())
}

// ── helpers ─────────────────────────────────────────────────────────────────

fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

fn check_text(field: &str, s: &str, max: usize) -> Result<()> {
    if s.trim().is_empty() {
        return invalid(field, "must not be empty");
    }
    if s.chars().count() > max {
        return invalid(field, format!("is longer than {max} characters"));
    }
    if has_control(s) {
        return invalid(field, "contains control characters");
    }
    Ok(())
}

/// A relative path inside the package: no absolute paths, no `.` or `..`
/// components, no empty components, no control characters.
fn check_relative_path(field: &str, p: &str) -> Result<()> {
    if p.is_empty() || p.starts_with('/') || has_control(p) || p.contains('\\') {
        return invalid(field, "must be a relative path inside the package");
    }
    if p.split('/').any(|c| c.is_empty() || c == "." || c == "..") {
        return invalid(field, "must be a normalized relative path without . or ..");
    }
    Ok(())
}

/// An absolute, normalized path.
fn check_absolute_path(field: &str, p: &str) -> Result<()> {
    if !p.starts_with('/') || has_control(p) || p.contains('\\') {
        return invalid(field, format!("{p:?} must be an absolute path"));
    }
    if p != "/"
        && p[1..]
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
    {
        return invalid(field, format!("{p:?} must be normalized, without . or .."));
    }
    Ok(())
}

fn check_cidr(field: &str, s: &str) -> Result<()> {
    let (addr, prefix) = s.split_once('/').unwrap_or((s, ""));
    let Ok(ip) = addr.parse::<IpAddr>() else {
        return invalid(field, format!("{s:?} is not an address range"));
    };
    let max = if ip.is_ipv4() { 32 } else { 128 };
    match prefix.parse::<u8>() {
        Ok(n) if n <= max => Ok(()),
        _ => invalid(
            field,
            format!("{s:?} needs a prefix length of at most {max}"),
        ),
    }
}

/// Whether an authority string carries an explicit port.
fn has_port(authority: &str) -> bool {
    if let Some(rest) = authority.strip_prefix('[') {
        rest.split_once(']')
            .is_some_and(|(_, after)| after.starts_with(':'))
    } else {
        authority.contains(':')
    }
}

/// `host:port`, where host is a DNS name, an IPv4 address or a bracketed IPv6 address.
fn check_host_port(field: &str, s: &str) -> Result<()> {
    let bad = || invalid(field, format!("{s:?} must be host:port"));
    let (host, port) = if let Some(rest) = s.strip_prefix('[') {
        let Some((h, after)) = rest.split_once(']') else {
            return bad();
        };
        let Some(p) = after.strip_prefix(':') else {
            return bad();
        };
        if h.parse::<std::net::Ipv6Addr>().is_err() {
            return bad();
        }
        (h, p)
    } else {
        let Some((h, p)) = s.rsplit_once(':') else {
            return bad();
        };
        let dns_ok = !h.is_empty()
            && h.len() <= 253
            && h.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            });
        if !dns_ok {
            return bad();
        }
        (h, p)
    };
    let _ = host;
    match port.parse::<u16>() {
        Ok(p) if p != 0 => Ok(()),
        _ => bad(),
    }
}

#[cfg(test)]
mod tests {
    use crate::{parse, Correlation, HomeAccess, Instancing, ManifestError, NetworkMode};

    const FULL: &str = r#"
name: postgres
version: 2.1.0
description: >
  PostgreSQL query, schema inspection, and LLM-assisted analysis.
author: KBI Community
license: MIT
runtime:
  type: binary
  entry: bin/mcp-postgres
  transport: socket
trust:
  minimum_ring: 1
  network:
    mode: direct
    destinations: ["127.0.0.1/32", "::1/128"]
    ports: [5432]
    protocols: [tcp]
    resolver: none
  filesystem:
    state: true
    state_size_estimate: 50M
  capabilities: []
mcp:
  protocol_version: "2025-11-25"
  correlation: echo
  tools_list_changed: true
tools:
  - name: query
    description: "Execute a read-only SQL query."
  - name: analyze
    description: "Analyze results."
    sampling: true
sampling:
  tools_requiring_sampling: [analyze]
  limits:
    max_tokens_per_call: 2000
    max_rounds_per_invocation: 3
    max_concurrent_sampling: 1
  tool_use_in_sampling:
    allowed: false
    own_tools_only: true
  content_inspection:
    allow_system_prompt: true
    max_message_length: 10000
  purpose: "Interpret query results."
elicitation:
  tools_requiring_elicitation: []
resources:
  - uri: "skill://postgres/SKILL.md"
    name: "Postgres MCP Skill Guide"
    mime_type: text/markdown
prompts:
  - name: audit_report
    description: "Security audit."
config:
  - key: DATABASE_URL
    required: true
    secret: true
  - key: MAX_ROWS
    default: "1000"
"#;

    const MINIMAL: &str = r#"
name: word-counter
version: 1.0.0
description: "Count words, lines, and characters in text."
runtime:
  type: node
  entry: index.js
  transport: stdio
trust:
  minimum_ring: 2
  network:
    mode: none
resources:
  - uri: "skill://word-counter/SKILL.md"
"#;

    const REMOTE: &str = r#"
name: github
version: 1.4.0
description: "GitHub issues, pull requests, and repository search."
runtime:
  type: remote
  transport: http
  http:
    mode: remote
    endpoint: https://mcp.example.com/mcp
trust:
  minimum_ring: 1
  network:
    mode: proxied
    hosts: ["mcp.example.com:443"]
  filesystem:
    state: true
auth:
  type: oauth
  credential: oauth
resources:
  - uri: "skill://github/SKILL.md"
"#;

    fn err_field(yaml: &str) -> String {
        match parse(yaml) {
            Err(ManifestError::Invalid { field, .. }) => field,
            Err(ManifestError::Parse(e)) => format!("parse: {e}"),
            Ok(_) => panic!("expected an error"),
        }
    }

    #[test]
    fn architecture_examples_parse() {
        let m = parse(FULL).unwrap();
        assert_eq!(m.name, "postgres");
        assert_eq!(
            m.summary(),
            "PostgreSQL query, schema inspection, and LLM-assisted analysis."
        );
        assert_eq!(m.mcp.correlation, Correlation::Echo);
        assert_eq!(m.trust.network.mode, NetworkMode::Direct);
        assert!(m.skill_resource().is_some());

        let m = parse(MINIMAL).unwrap();
        assert_eq!(m.trust.minimum_ring, 2);
        assert_eq!(m.mcp.correlation, Correlation::None);
        assert_eq!(m.runtime.instancing, Instancing::Shared);

        let m = parse(REMOTE).unwrap();
        assert_eq!(m.runtime.entry, None);
    }

    #[test]
    fn unknown_and_removed_fields_are_rejected() {
        let with_arguments = FULL.replace(
            "  - name: query\n    description: \"Execute a read-only SQL query.\"\n",
            "  - name: query\n    arguments:\n      sql: {type: string}\n",
        );
        assert!(err_field(&with_arguments).starts_with("parse"));
        let with_confirmation = FULL.replace(
            "  purpose: \"Interpret",
            "  confirmation:\n    required: true\n  purpose: \"Interpret",
        );
        assert!(err_field(&with_confirmation).starts_with("parse"));
        let unknown_top = format!("{MINIMAL}surprise: 1\n");
        assert!(err_field(&unknown_top).starts_with("parse"));
    }

    #[test]
    fn names_are_checked() {
        assert_eq!(
            err_field(&MINIMAL.replace("name: word-counter", "name: ../x")),
            "name"
        );
        assert_eq!(
            err_field(&MINIMAL.replace("name: word-counter", "name: policy")),
            "name"
        );
        assert_eq!(
            err_field(&MINIMAL.replace("name: word-counter", "name: My_Server")),
            "name"
        );
    }

    #[test]
    fn entry_must_stay_inside_the_package() {
        for bad in ["/usr/bin/x", "../x", "bin/../../x", "bin//x", "./x"] {
            let y = MINIMAL.replace("entry: index.js", &format!("entry: \"{bad}\""));
            assert_eq!(err_field(&y), "runtime.entry", "{bad}");
        }
        let injected = MINIMAL.replace(
            "entry: index.js",
            "entry: \"index.js\\nExecStartPre=+/bin/sh\"",
        );
        assert_eq!(err_field(&injected), "runtime.entry");
    }

    #[test]
    fn ring_rules() {
        assert_eq!(
            err_field(&MINIMAL.replace("minimum_ring: 2", "minimum_ring: 0")),
            "trust.minimum_ring"
        );
        assert_eq!(
            err_field(&MINIMAL.replace("minimum_ring: 2", "minimum_ring: 3")),
            "trust.minimum_ring"
        );
        let r2_net = REMOTE.replace("minimum_ring: 1", "minimum_ring: 2");
        assert_eq!(err_field(&r2_net), "trust.network.mode");
        let r2_cap = MINIMAL.replace(
            "    mode: none\n",
            "    mode: none\n  capabilities: [CAP_NET_RAW]\n",
        );
        assert_eq!(err_field(&r2_cap), "trust.capabilities");
    }

    #[test]
    fn network_rules() {
        let no_dest = FULL.replace("    destinations: [\"127.0.0.1/32\", \"::1/128\"]\n", "");
        assert_eq!(err_field(&no_dest), "trust.network.destinations");
        let bad_cidr = FULL.replace("\"127.0.0.1/32\"", "\"127.0.0.1/33\"");
        assert_eq!(err_field(&bad_cidr), "trust.network.destinations");
        let bad_host = REMOTE.replace("[\"mcp.example.com:443\"]", "[\"mcp.example.com\"]");
        assert_eq!(err_field(&bad_host), "trust.network.hosts");
        let endpoint_not_listed =
            REMOTE.replace("[\"mcp.example.com:443\"]", "[\"other.example.com:443\"]");
        assert_eq!(err_field(&endpoint_not_listed), "runtime.http.endpoint");
        let plain_http_proxied =
            REMOTE.replace("https://mcp.example.com/mcp", "http://nas.local:8080/mcp");
        assert_eq!(err_field(&plain_http_proxied), "runtime.http.endpoint");
        let resolver_proxied = REMOTE.replace("    hosts:", "    resolver: system\n    hosts:");
        assert_eq!(err_field(&resolver_proxied), "trust.network.resolver");
    }

    #[test]
    fn plain_http_uses_direct_mode() {
        let y = REMOTE
            .replace(
                "https://mcp.example.com/mcp",
                "http://192.168.1.20:8080/mcp",
            )
            .replace(
                "    mode: proxied\n    hosts: [\"mcp.example.com:443\"]",
                "    mode: direct\n    destinations: [\"192.168.1.20/32\"]\n    ports: [8080]",
            );
        assert!(parse(&y).is_ok(), "{:?}", parse(&y));
    }

    #[test]
    fn scope_consistency() {
        let unlisted = FULL.replace(
            "  tools_requiring_sampling: [analyze]",
            "  tools_requiring_sampling: []",
        );
        assert_eq!(err_field(&unlisted), "sampling.tools_requiring_sampling");
        let unknown = FULL.replace("[analyze]", "[analyze, query]");
        assert_eq!(err_field(&unknown), "sampling.tools_requiring_sampling");
        let elicit = FULL.replace(
            "    sampling: true\n",
            "    sampling: true\n    elicitation: true\n",
        );
        assert_eq!(
            err_field(&elicit),
            "elicitation.tools_requiring_elicitation"
        );
    }

    #[test]
    fn per_agent_and_home_access() {
        let home_shared = MINIMAL.replace(
            "    mode: none\n",
            "    mode: none\n  home_access: read-only\n",
        );
        assert_eq!(err_field(&home_shared), "trust.home_access");
        let per_agent = home_shared.replace(
            "  transport: stdio\n",
            "  transport: stdio\n  instancing: per-agent\n",
        );
        let m = parse(&per_agent).unwrap();
        assert_eq!(m.runtime.instancing, Instancing::PerAgent);
        assert_eq!(m.trust.home_access, HomeAccess::ReadOnly);
        let rw_ring2 = per_agent.replace("home_access: read-only", "home_access: read-write");
        assert_eq!(err_field(&rw_ring2), "trust.home_access");
    }

    #[test]
    fn skill_resource_required() {
        let y = MINIMAL.replace(
            "  - uri: \"skill://word-counter/SKILL.md\"\n",
            "  - uri: \"skill://other/SKILL.md\"\n",
        );
        assert_eq!(err_field(&y), "resources");
    }

    #[test]
    fn config_keys() {
        assert_eq!(
            err_field(&FULL.replace("key: MAX_ROWS", "key: max-rows")),
            "config.key"
        );
        assert_eq!(
            err_field(&FULL.replace("key: MAX_ROWS", "key: DATABASE_URL")),
            "config.key"
        );
        let secret_default = FULL.replace(
            "    secret: true\n",
            "    secret: true\n    default: \"x\"\n",
        );
        assert_eq!(err_field(&secret_default), "config.default");
    }

    #[test]
    fn auth_rules() {
        assert_eq!(
            err_field(&REMOTE.replace("  credential: oauth\n", "")),
            "auth.credential"
        );
        assert_eq!(
            err_field(&REMOTE.replace("credential: oauth", "credential: ../oauth")),
            "auth.credential"
        );
    }
}
