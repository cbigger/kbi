//! Approval records, `/etc/kbi/approvals/<server>.yaml` (architecture.md
//! 10.1; ADR-0010 d6; ADR-0027 d2).
//!
//! Written by root through the CLI. kbi-apply reads them to check every
//! request: a request that exceeds its server's approval is rejected in full
//! (ADR-0008 d4). They are root-authored YAML, which kbi-apply may parse;
//! package-supplied YAML it never parses (ADR-0027 d1). Parsing is strict:
//! an unknown field in root's record is reported rather than ignored, so a
//! typo cannot silently widen or narrow what was meant.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

use crate::requests::{HomeAccess, Host, Package, Resolver, Transport};

/// Largest approval record read.
const MAX_RECORD: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NetworkMode {
    None,
    Direct,
    Proxied,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovedNetwork {
    pub mode: NetworkMode,
    #[serde(default)]
    pub destinations: Vec<String>,
    #[serde(default)]
    pub ports: Vec<u16>,
    #[serde(default = "no_resolver")]
    pub resolver: Resolver,
    #[serde(default)]
    pub hosts: Vec<Host>,
    #[serde(default)]
    pub auth_hosts: Vec<String>,
}

fn no_resolver() -> Resolver {
    Resolver::None
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovedPaths {
    #[serde(default)]
    pub read_only: Vec<String>,
    #[serde(default)]
    pub read_write: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovedLimits {
    /// Such as `1G`, `512M` or a number of bytes.
    pub memory: String,
    pub tasks: u32,
    /// Such as `50%`.
    pub cpu_quota: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovedTool {
    pub max_tokens: u32,
    pub max_rounds: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovedSampling {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub tools: BTreeMap<String, ApprovedTool>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovedElicitation {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub tools: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Instancing {
    Shared,
    PerAgent,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub server: String,
    #[serde(default)]
    pub approved_at: Option<String>,
    pub package: Package,
    pub ring: u8,
    pub transport: Transport,
    pub network: ApprovedNetwork,
    #[serde(default)]
    pub paths: ApprovedPaths,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub limits: ApprovedLimits,
    #[serde(default)]
    pub sampling: ApprovedSampling,
    #[serde(default)]
    pub elicitation: ApprovedElicitation,
    pub instancing: Instancing,
    #[serde(default = "no_home")]
    pub home_access: HomeAccess,
    pub max_sessions: u32,
    #[serde(default)]
    pub forward_roots: bool,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub skill_uri: Option<String>,
}

fn no_home() -> HomeAccess {
    HomeAccess::None
}

/// `1G`, `512M`, `64K` or a plain number of bytes.
pub fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim();
    let (digits, factor) = match s.chars().last()? {
        'K' => (&s[..s.len() - 1], 1u64 << 10),
        'M' => (&s[..s.len() - 1], 1u64 << 20),
        'G' => (&s[..s.len() - 1], 1u64 << 30),
        'T' => (&s[..s.len() - 1], 1u64 << 40),
        _ => (s, 1),
    };
    digits.parse::<u64>().ok()?.checked_mul(factor)
}

/// `50%` as 50.
pub fn parse_percent(s: &str) -> Option<u32> {
    s.trim().strip_suffix('%')?.parse().ok()
}

impl Approval {
    pub fn memory(&self) -> Option<u64> {
        parse_size(&self.limits.memory)
    }

    pub fn cpu(&self) -> Option<u32> {
        parse_percent(&self.limits.cpu_quota)
    }
}

/// Read `<dir>/<server>.yaml`. The server name must already be valid, so
/// the path cannot leave `dir`. A symlinked record is refused.
pub fn load(dir: &Path, server: &str) -> Result<Approval, String> {
    let path = dir.join(format!("{server}.yaml"));
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|e| {
            format!(
                "no usable approval record for {server} ({}: {e})",
                path.display()
            )
        })?;
    let mut text = String::new();
    file.by_ref()
        .take(MAX_RECORD + 1)
        .read_to_string(&mut text)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if text.len() as u64 > MAX_RECORD {
        return Err(format!(
            "{} is larger than {MAX_RECORD} bytes",
            path.display()
        ));
    }
    let approval: Approval = serde_yaml::from_str(&text)
        .map_err(|e| format!("the approval record {} is invalid: {e}", path.display()))?;
    if approval.server != server {
        return Err(format!(
            "the approval record {} names server {:?}",
            path.display(),
            approval.server
        ));
    }
    Ok(approval)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub const POSTGRES: &str = r#"
server: postgres
approved_at: 2026-11-05T14:02:11Z
package:
  version: 2.1.0
  digest: sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
ring: 1
transport: socket
network:
  mode: direct
  destinations: ["127.0.0.1/32", "::1/128"]
  ports: [5432]
  resolver: none
  hosts: []
  auth_hosts: []
paths:
  read_only: []
  read_write: []
capabilities: []
limits: { memory: 1G, tasks: 64, cpu_quota: 50% }
sampling:
  enabled: true
  tools: { analyze: { max_tokens: 2000, max_rounds: 3 }, explain: { max_tokens: 2000, max_rounds: 3 } }
elicitation:
  enabled: false
  tools: {}
instancing: shared
home_access: none
max_sessions: 4
forward_roots: false
summary: "PostgreSQL query, schema inspection, and LLM-assisted analysis."
skill_uri: skill://postgres/SKILL.md
"#;

    #[test]
    fn the_documented_record_loads() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("postgres.yaml"), POSTGRES).unwrap();
        let a = load(dir.path(), "postgres").unwrap();
        assert_eq!(a.ring, 1);
        assert_eq!(a.memory(), Some(1 << 30));
        assert_eq!(a.cpu(), Some(50));
        assert_eq!(a.sampling.tools["analyze"].max_tokens, 2000);
        assert_eq!(a.instancing, Instancing::Shared);
        assert_eq!(a.skill_uri.as_deref(), Some("skill://postgres/SKILL.md"));
    }

    #[test]
    fn problems_with_roots_record_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path(), "postgres")
            .unwrap_err()
            .contains("no usable approval record"));
        std::fs::write(
            dir.path().join("postgres.yaml"),
            POSTGRES.replace("max_sessions", "max_sesions"),
        )
        .unwrap();
        assert!(
            load(dir.path(), "postgres")
                .unwrap_err()
                .contains("max_sesions"),
            "a typo is named"
        );
        std::fs::write(
            dir.path().join("postgres.yaml"),
            POSTGRES.replace("server: postgres", "server: github"),
        )
        .unwrap();
        assert!(load(dir.path(), "postgres")
            .unwrap_err()
            .contains("names server"));
        std::fs::remove_file(dir.path().join("postgres.yaml")).unwrap();
        std::fs::write(dir.path().join("real.yaml"), POSTGRES).unwrap();
        std::os::unix::fs::symlink(
            dir.path().join("real.yaml"),
            dir.path().join("postgres.yaml"),
        )
        .unwrap();
        assert!(
            load(dir.path(), "postgres").is_err(),
            "a symlinked record is refused"
        );
    }

    #[test]
    fn sizes_and_percentages() {
        assert_eq!(parse_size("512M"), Some(512 << 20));
        assert_eq!(parse_size("4096"), Some(4096));
        assert_eq!(parse_size("1T"), Some(1 << 40));
        assert_eq!(parse_size("1.5G"), None);
        assert_eq!(parse_size("G"), None);
        assert_eq!(parse_percent("50%"), Some(50));
        assert_eq!(parse_percent("50"), None);
    }
}
