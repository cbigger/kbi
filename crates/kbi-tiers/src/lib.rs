//! Tier configuration, `/etc/kbi/tiers.yaml` (architecture.md section 8).
//!
//! One definition shared by the kernel (which reads it for the fallback in
//! ADR-0019 d10), agent-gateway (Phase 6) and `kbi tier` (which writes it).
//!
//! The file controls placement only:
//! - `tier1`: tools listed directly in `tools/list`, as `{server, tools}`
//!   entries (ADR-0012 d17);
//! - `hide`: tools or prompts, by original name, that are neither listed nor
//!   callable (ADR-0015 d8);
//! - `agent_overrides`: whole servers promoted to Tier 1 for one agent,
//!   keyed by username.
//!
//! There are no gates here. The exec gate on core-fs `write_file` and
//! `execute_command` is compiled into the kernel and is the only tool-level
//! gate; KBI has no per-tool permissions (ADR-0010 d18, ADR-0023).
//!
//! The file is written by root. As with kernel.toml (ADR-0018 d13), unknown
//! keys and invalid entries produce warnings and are skipped; only a file that
//! is not YAML at all is an error.

use std::collections::{BTreeMap, BTreeSet};

use serde_yaml::{Mapping, Value};
use thiserror::Error;

pub const DEFAULT_PATH: &str = "/etc/kbi/tiers.yaml";

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TierError {
    #[error("failed to parse tiers.yaml: {0}")]
    Parse(String),
}

/// Tools of one server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerTools {
    pub server: String,
    pub tools: BTreeSet<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentOverride {
    /// Servers whose every tool is Tier 1 for this agent.
    pub tier1_additions: BTreeSet<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TierConfig {
    pub tier1: Vec<ServerTools>,
    /// Server → original tool or prompt names hidden from every agent.
    pub hide: BTreeMap<String, BTreeSet<String>>,
    /// Username → promotions.
    pub agent_overrides: BTreeMap<String, AgentOverride>,
}

impl TierConfig {
    /// Parse tiers.yaml. Returns the configuration and any warnings.
    pub fn parse(text: &str) -> Result<(TierConfig, Vec<String>), TierError> {
        let value: Value =
            serde_yaml::from_str(text).map_err(|e| TierError::Parse(e.to_string()))?;
        let mut warnings = Vec::new();
        let mut config = TierConfig::default();
        let map = match value {
            Value::Null => return Ok((config, warnings)),
            Value::Mapping(m) => m,
            _ => return Err(TierError::Parse("the top level must be a mapping".into())),
        };
        for (key, value) in map {
            let Some(key) = key.as_str() else {
                warnings.push("ignoring a non-string top-level key".into());
                continue;
            };
            match key {
                "tier1" => config.tier1 = server_tools_list(key, value, &mut warnings),
                "tier1_gated" => warnings.push(
                    "tier1_gated is no longer supported and is ignored: the core-fs exec gate \
                     is compiled in, and there are no per-tool permissions (ADR-0023)"
                        .into(),
                ),
                "tier2" => {
                    if value.as_str() != Some("all_others") {
                        warnings
                            .push("tier2: the only supported value is all_others; ignoring".into());
                    }
                }
                "hide" => config.hide = hide(value, &mut warnings),
                "agent_overrides" => config.agent_overrides = overrides(value, &mut warnings),
                other => warnings.push(format!("unknown key {other:?}; ignoring")),
            }
        }
        Ok((config, warnings))
    }

    /// Whether `server` is promoted to Tier 1 as a whole for `username`.
    pub fn is_promoted(&self, server: &str, username: Option<&str>) -> bool {
        username
            .and_then(|u| self.agent_overrides.get(u))
            .is_some_and(|o| o.tier1_additions.contains(server))
    }

    /// Whether `tool` of `server` is listed directly for `username`.
    pub fn is_tier1(&self, server: &str, tool: &str, username: Option<&str>) -> bool {
        self.is_promoted(server, username)
            || self
                .tier1
                .iter()
                .any(|e| e.server == server && e.tools.contains(tool))
    }

    /// Whether `server` has any Tier 1 placement for `username`: a `tier1`
    /// entry or a promotion.
    pub fn has_tier1_placement(&self, server: &str, username: Option<&str>) -> bool {
        self.is_promoted(server, username) || self.tier1.iter().any(|e| e.server == server)
    }

    /// Servers with Tier 1 placement for `username`.
    pub fn tier1_servers(&self, username: Option<&str>) -> BTreeSet<String> {
        let mut servers: BTreeSet<String> = self.tier1.iter().map(|e| e.server.clone()).collect();
        if let Some(o) = username.and_then(|u| self.agent_overrides.get(u)) {
            servers.extend(o.tier1_additions.iter().cloned());
        }
        servers
    }

    /// Whether a tool or prompt is hidden from every agent.
    pub fn is_hidden(&self, server: &str, name: &str) -> bool {
        self.hide.get(server).is_some_and(|h| h.contains(name))
    }
}

fn strings(field: &str, value: Value, warnings: &mut Vec<String>) -> BTreeSet<String> {
    let Value::Sequence(items) = value else {
        warnings.push(format!("{field}: expected a list; ignoring"));
        return BTreeSet::new();
    };
    let mut out = BTreeSet::new();
    for item in items {
        match item {
            Value::String(s) => {
                out.insert(s);
            }
            _ => warnings.push(format!("{field}: ignoring a non-string entry")),
        }
    }
    out
}

fn server_name(field: &str, name: &str, warnings: &mut Vec<String>) -> bool {
    match kbi_names::validate_server_name(name) {
        Ok(()) => true,
        Err(e) => {
            warnings.push(format!("{field}: server {name:?}: {e}; ignoring"));
            false
        }
    }
}

fn server_tools_list(field: &str, value: Value, warnings: &mut Vec<String>) -> Vec<ServerTools> {
    let items = match value {
        Value::Null => return Vec::new(),
        Value::Sequence(items) => items,
        _ => {
            warnings.push(format!(
                "{field}: expected a list of {{server, tools}}; ignoring"
            ));
            return Vec::new();
        }
    };
    let mut out: Vec<ServerTools> = Vec::new();
    for item in items {
        let Value::Mapping(m) = item else {
            warnings.push(format!(
                "{field}: expected {{server, tools}} entries; ignoring one"
            ));
            continue;
        };
        let Some(entry) = server_tools_entry(field, m, warnings) else {
            continue;
        };
        // Entries for the same server are merged.
        match out.iter_mut().find(|e| e.server == entry.server) {
            Some(existing) => existing.tools.extend(entry.tools),
            None => out.push(entry),
        }
    }
    out
}

fn server_tools_entry(field: &str, m: Mapping, warnings: &mut Vec<String>) -> Option<ServerTools> {
    let mut server = None;
    let mut tools = BTreeSet::new();
    for (k, v) in m {
        match k.as_str() {
            Some("server") => match v {
                Value::String(s) => server = Some(s),
                _ => warnings.push(format!("{field}: server must be a string")),
            },
            Some("tools") => tools = strings(&format!("{field}.tools"), v, warnings),
            Some(other) => warnings.push(format!("{field}: unknown key {other:?}; ignoring")),
            None => warnings.push(format!("{field}: ignoring a non-string key")),
        }
    }
    let Some(server) = server else {
        warnings.push(format!("{field}: an entry has no server; ignoring it"));
        return None;
    };
    if !server_name(field, &server, warnings) {
        return None;
    }
    Some(ServerTools { server, tools })
}

fn hide(value: Value, warnings: &mut Vec<String>) -> BTreeMap<String, BTreeSet<String>> {
    let m = match value {
        Value::Null => return BTreeMap::new(),
        Value::Mapping(m) => m,
        _ => {
            warnings.push("hide: expected a mapping of server to names; ignoring".into());
            return BTreeMap::new();
        }
    };
    let mut out = BTreeMap::new();
    for (k, v) in m {
        let Some(server) = k.as_str() else {
            warnings.push("hide: ignoring a non-string key".into());
            continue;
        };
        if server_name("hide", server, warnings) {
            let names = strings(&format!("hide.{server}"), v, warnings);
            out.insert(server.to_string(), names);
        }
    }
    out
}

fn overrides(value: Value, warnings: &mut Vec<String>) -> BTreeMap<String, AgentOverride> {
    let m = match value {
        Value::Null => return BTreeMap::new(),
        Value::Mapping(m) => m,
        _ => {
            warnings.push("agent_overrides: expected a mapping keyed by username; ignoring".into());
            return BTreeMap::new();
        }
    };
    let mut out = BTreeMap::new();
    for (k, v) in m {
        let Some(user) = k.as_str() else {
            warnings.push("agent_overrides: ignoring a non-string key".into());
            continue;
        };
        if let Err(e) = kbi_names::validate_username(user) {
            warnings.push(format!("agent_overrides: username {user:?}: {e}; ignoring"));
            continue;
        }
        let Value::Mapping(fields) = v else {
            warnings.push(format!(
                "agent_overrides.{user}: expected a mapping; ignoring"
            ));
            continue;
        };
        let mut o = AgentOverride::default();
        for (fk, fv) in fields {
            match fk.as_str() {
                Some("tier1_additions") => {
                    let field = format!("agent_overrides.{user}.tier1_additions");
                    o.tier1_additions = strings(&field, fv, warnings)
                        .into_iter()
                        .filter(|s| server_name(&field, s, warnings))
                        .collect();
                }
                Some(other) => warnings.push(format!(
                    "agent_overrides.{user}: unknown key {other:?}; ignoring"
                )),
                None => warnings.push(format!("agent_overrides.{user}: ignoring a non-string key")),
            }
        }
        out.insert(user.to_string(), o);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
tier1:
  - server: core-fs
    tools: [read_file, list_directory, search_files, grep, write_file, execute_command]
tier2: all_others
hide:
  github: [delete_repository]
agent_overrides:
  alice:
    tier1_additions: [postgres]
"#;

    #[test]
    fn shipped_file_parses_cleanly() {
        let (c, w) = TierConfig::parse(include_str!("../../../config/tiers.yaml")).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert!(c.is_tier1("core-fs", "read_file", None));
        assert!(c.is_tier1("core-fs", "write_file", None));
    }

    #[test]
    fn placement_promotions_and_hide() {
        let (c, w) = TierConfig::parse(SAMPLE).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert!(c.is_tier1("core-fs", "grep", Some("bob")));
        assert!(!c.is_tier1("core-fs", "chmod", Some("bob")));
        assert!(c.is_tier1("postgres", "query", Some("alice")));
        assert!(!c.is_tier1("postgres", "query", Some("bob")));
        assert!(!c.is_tier1("postgres", "query", None));
        assert!(c.has_tier1_placement("core-fs", None));
        assert!(c.has_tier1_placement("postgres", Some("alice")));
        assert!(!c.has_tier1_placement("github", Some("alice")));
        assert_eq!(
            c.tier1_servers(Some("alice")),
            BTreeSet::from(["core-fs".to_string(), "postgres".to_string()])
        );
        assert!(c.is_hidden("github", "delete_repository"));
        assert!(!c.is_hidden("github", "search"));
    }

    #[test]
    fn tier1_gated_warns_and_is_ignored() {
        let text = "tier1_gated:\n  - server: core-fs\n    tools: [read_file]\n    requires_group: kbi-exec\n";
        let (c, w) = TierConfig::parse(text).unwrap();
        assert_eq!(c, TierConfig::default());
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("tier1_gated is no longer supported"));
    }

    #[test]
    fn empty_file_is_empty_config() {
        assert_eq!(TierConfig::parse("").unwrap().0, TierConfig::default());
        assert_eq!(
            TierConfig::parse("# nothing\n").unwrap().0,
            TierConfig::default()
        );
    }

    #[test]
    fn invalid_yaml_is_an_error() {
        assert!(TierConfig::parse("tier1: [").is_err());
        assert!(TierConfig::parse("- a\n- b\n").is_err());
    }

    #[test]
    fn bad_entries_warn_and_are_skipped() {
        let text = r#"
tier1:
  - server: Not_A_Server
    tools: [x]
  - tools: [y]
  - server: core-fs
    tools: [read_file]
    colour: blue
  - server: core-fs
    tools: [grep]
tier2: some
hide:
  github: delete_repository
agent_overrides:
  "Bad User":
    tier1_additions: [postgres]
  bob:
    tier1_additions: [postgres, "bad/name"]
surprise: 1
"#;
        let (c, w) = TierConfig::parse(text).unwrap();
        assert_eq!(c.tier1.len(), 1);
        assert_eq!(
            c.tier1[0].tools,
            BTreeSet::from(["read_file".to_string(), "grep".to_string()])
        );
        assert!(c.hide["github"].is_empty());
        assert!(!c.agent_overrides.contains_key("Bad User"));
        assert_eq!(
            c.agent_overrides["bob"].tier1_additions,
            BTreeSet::from(["postgres".to_string()])
        );
        for needle in [
            "Not_A_Server",
            "no server",
            "colour",
            "tier2",
            "hide.github",
            "Bad User",
            "bad/name",
            "surprise",
        ] {
            assert!(
                w.iter().any(|m| m.contains(needle)),
                "no warning for {needle}: {w:?}"
            );
        }
    }
}
