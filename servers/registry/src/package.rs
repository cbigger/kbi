use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::Deserialize;

// ---------------------------------------------------------------------------
// KBI Package Manifest types (duplicated from policy server — same schema)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub description: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub repository: Option<String>,

    pub runtime: RuntimeConfig,
    pub trust: TrustConfig,
    #[serde(default)]
    pub mcp: McpConfig,

    #[serde(default)]
    pub tools: Vec<ToolDecl>,
    #[serde(default)]
    pub sampling: Option<SamplingConfig>,
    #[serde(default)]
    pub resources: Vec<ResourceDecl>,
    #[serde(default)]
    pub prompts: Vec<PromptDecl>,
    #[serde(default)]
    pub config: Vec<ConfigDecl>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RuntimeConfig {
    #[serde(rename = "type")]
    pub runtime_type: String,
    pub entry: String,
    #[serde(default)]
    pub node_version: Option<String>,
    #[serde(default)]
    pub python_version: Option<String>,
    #[serde(default)]
    pub container_image: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TrustConfig {
    pub minimum_ring: u8,
    #[serde(default)]
    pub network: NetworkConfig,
    #[serde(default)]
    pub filesystem: FilesystemConfig,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub syscall_extras: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct NetworkConfig {
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub destinations: Vec<String>,
    #[serde(default)]
    pub ports: Vec<u16>,
    #[serde(default)]
    pub protocols: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct FilesystemConfig {
    #[serde(default)]
    pub state: bool,
    #[serde(default)]
    pub state_size_estimate: Option<String>,
    #[serde(default)]
    pub extra_read_paths: Vec<String>,
    #[serde(default)]
    pub extra_write_paths: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct McpConfig {
    #[serde(default = "default_protocol_version")]
    pub protocol_version: String,
    #[serde(default)]
    pub tools_list_changed: bool,
    #[serde(default)]
    pub resources_list_changed: bool,
    #[serde(default)]
    pub prompts_list_changed: bool,
    #[serde(default)]
    pub resources_subscribe: bool,
}

fn default_protocol_version() -> String {
    "2025-11-25".into()
}

#[derive(Debug, Clone, Deserialize)]
pub struct ToolDecl {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub sampling: bool,
    #[serde(default)]
    pub arguments: serde_yaml::Value,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SamplingConfig {
    #[serde(default)]
    pub tools_requiring_sampling: Vec<String>,
    #[serde(default)]
    pub limits: SamplingLimits,
    #[serde(default)]
    pub confirmation: SamplingConfirmation,
    #[serde(default)]
    pub tool_use_in_sampling: ToolUsePolicy,
    #[serde(default)]
    pub content_inspection: ContentPolicy,
    #[serde(default)]
    pub purpose: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SamplingLimits {
    #[serde(default = "default_max_tokens")]
    pub max_tokens_per_call: u64,
    #[serde(default = "default_max_rounds")]
    pub max_rounds_per_invocation: u32,
    #[serde(default = "default_one")]
    pub max_concurrent_sampling: u32,
}

fn default_max_tokens() -> u64 { 2000 }
fn default_max_rounds() -> u32 { 3 }
fn default_one() -> u32 { 1 }

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SamplingConfirmation {
    #[serde(default = "default_true")]
    pub required: bool,
    #[serde(default)]
    pub first_only: bool,
}

fn default_true() -> bool { true }

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ToolUsePolicy {
    #[serde(default)]
    pub allowed: bool,
    #[serde(default = "default_true")]
    pub own_tools_only: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ContentPolicy {
    #[serde(default = "default_true")]
    pub allow_system_prompt: bool,
    #[serde(default = "default_max_message_length")]
    pub max_message_length: u64,
}

fn default_max_message_length() -> u64 { 10000 }

#[derive(Debug, Clone, Deserialize)]
pub struct ResourceDecl {
    pub uri: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub mime_type: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PromptDecl {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub arguments: Vec<serde_yaml::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConfigDecl {
    pub key: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub default: Option<String>,
}

// ---------------------------------------------------------------------------
// Package info (result of validation)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct PackageInfo {
    pub manifest: Manifest,
    pub package_dir: PathBuf,
    pub has_skill_md: bool,
    pub entry_path: PathBuf,
}

// ---------------------------------------------------------------------------
// Parsing and validation
// ---------------------------------------------------------------------------

/// Parse a manifest from a YAML string.
pub fn parse_manifest(yaml: &str) -> Result<Manifest> {
    let manifest: Manifest =
        serde_yaml::from_str(yaml).context("failed to parse kbi-manifest.yaml")?;
    validate_manifest(&manifest)?;
    Ok(manifest)
}

/// Validate manifest field constraints.
pub fn validate_manifest(m: &Manifest) -> Result<()> {
    if m.name.is_empty() {
        bail!("manifest: name is required");
    }
    if m.version.is_empty() {
        bail!("manifest: version is required");
    }
    if m.description.is_empty() {
        bail!("manifest: description is required");
    }
    if m.trust.minimum_ring > 2 {
        bail!("manifest: minimum_ring must be 0, 1, or 2");
    }

    // Validate runtime type.
    match m.runtime.runtime_type.as_str() {
        "binary" | "node" | "python" | "container" => {}
        other => bail!("manifest: unknown runtime type '{other}'"),
    }

    // Validate sampling tool references.
    if let Some(ref sampling) = m.sampling {
        for tool_ref in &sampling.tools_requiring_sampling {
            let found = m.tools.iter().any(|t| t.name == *tool_ref && t.sampling);
            if !found {
                bail!(
                    "manifest: sampling.tools_requiring_sampling references '{}' \
                     which is not a tool with sampling: true",
                    tool_ref
                );
            }
        }
    }

    // Ring 2 constraints.
    if m.trust.minimum_ring == 2 {
        if m.trust.network.required {
            bail!("manifest: ring 2 servers cannot request network access");
        }
        if !m.trust.capabilities.is_empty() {
            bail!("manifest: ring 2 servers cannot request capabilities");
        }
    }

    Ok(())
}

/// Validate a package directory structure.
///
/// Checks that the manifest exists, parses correctly, and that the runtime
/// entry file is present. Returns a `PackageInfo` with validation results.
pub fn validate_package_structure(package_dir: &Path) -> Result<PackageInfo> {
    let manifest_path = package_dir.join("kbi-manifest.yaml");
    if !manifest_path.exists() {
        bail!(
            "package directory '{}' does not contain kbi-manifest.yaml",
            package_dir.display()
        );
    }

    let yaml = std::fs::read_to_string(&manifest_path)
        .with_context(|| format!("failed to read {}", manifest_path.display()))?;

    let manifest = parse_manifest(&yaml)?;

    // Check that the runtime entry file exists.
    let entry_path = package_dir.join(&manifest.runtime.entry);
    if !entry_path.exists() {
        bail!(
            "runtime entry '{}' not found in package directory '{}'",
            manifest.runtime.entry,
            package_dir.display()
        );
    }

    let has_skill_md = package_dir.join("SKILL.md").exists();

    Ok(PackageInfo {
        manifest,
        package_dir: package_dir.to_path_buf(),
        has_skill_md,
        entry_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const FULL_MANIFEST: &str = r#"
name: postgres
version: 2.1.0
description: "PostgreSQL database query, schema inspection, and LLM-powered analysis."
author: KBI Community
license: MIT

runtime:
  type: binary
  entry: bin/mcp-postgres

trust:
  minimum_ring: 1
  network:
    required: true
    destinations:
      - "10.0.0.0/8"
    ports: [5432]
    protocols: [tcp]
  filesystem:
    state: true
    state_size_estimate: 50M
  capabilities:
    - CAP_NET_BIND_SERVICE

mcp:
  protocol_version: "2025-11-25"
  tools_list_changed: true

tools:
  - name: query
    description: "Execute a read-only SQL query."
    sampling: false
  - name: analyze
    description: "Analyze results using LLM."
    sampling: true

sampling:
  tools_requiring_sampling:
    - analyze
  limits:
    max_tokens_per_call: 2000
    max_rounds_per_invocation: 3
  confirmation:
    required: true
  purpose: "Sampling used for analysis."

resources:
  - uri: "skill://postgres/SKILL.md"
    name: "Postgres Guide"
    mime_type: text/markdown

config:
  - key: DATABASE_URL
    required: true
    secret: true
"#;

    const MINIMAL_MANIFEST: &str = r#"
name: word-counter
version: 1.0.0
description: "Count words, lines, and characters."

runtime:
  type: node
  entry: index.js

trust:
  minimum_ring: 2
  network:
    required: false
  filesystem:
    state: false

tools:
  - name: count
    description: "Count words."
    sampling: false
"#;

    #[test]
    fn parse_full_manifest() {
        let m = parse_manifest(FULL_MANIFEST).unwrap();
        assert_eq!(m.name, "postgres");
        assert_eq!(m.version, "2.1.0");
        assert_eq!(m.trust.minimum_ring, 1);
        assert!(m.trust.network.required);
        assert_eq!(m.tools.len(), 2);
        assert!(m.tools[1].sampling);
        assert!(m.sampling.is_some());
        assert_eq!(m.config.len(), 1);
        assert!(m.config[0].secret);
    }

    #[test]
    fn parse_minimal_manifest() {
        let m = parse_manifest(MINIMAL_MANIFEST).unwrap();
        assert_eq!(m.name, "word-counter");
        assert_eq!(m.trust.minimum_ring, 2);
        assert!(!m.trust.network.required);
        assert!(m.sampling.is_none());
    }

    #[test]
    fn ring2_with_network_fails() {
        let yaml = r#"
name: bad
version: 1.0.0
description: "Bad server."
runtime:
  type: binary
  entry: bin/bad
trust:
  minimum_ring: 2
  network:
    required: true
"#;
        assert!(parse_manifest(yaml).is_err());
    }

    #[test]
    fn invalid_runtime_type_fails() {
        let yaml = r#"
name: bad
version: 1.0.0
description: "Bad server."
runtime:
  type: unknown
  entry: bin/bad
trust:
  minimum_ring: 1
"#;
        let err = parse_manifest(yaml).unwrap_err();
        assert!(err.to_string().contains("unknown runtime type"));
    }

    #[test]
    fn validate_package_structure_ok() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("kbi-manifest.yaml"), MINIMAL_MANIFEST).unwrap();
        fs::write(dir.path().join("index.js"), "// entry").unwrap();

        let info = validate_package_structure(dir.path()).unwrap();
        assert_eq!(info.manifest.name, "word-counter");
        assert!(!info.has_skill_md);
    }

    #[test]
    fn validate_package_with_skill_md() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("kbi-manifest.yaml"), MINIMAL_MANIFEST).unwrap();
        fs::write(dir.path().join("index.js"), "// entry").unwrap();
        fs::write(dir.path().join("SKILL.md"), "# Word Counter\n").unwrap();

        let info = validate_package_structure(dir.path()).unwrap();
        assert!(info.has_skill_md);
    }

    #[test]
    fn validate_package_missing_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let err = validate_package_structure(dir.path()).unwrap_err();
        assert!(err.to_string().contains("kbi-manifest.yaml"));
    }

    #[test]
    fn validate_package_missing_entry() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("kbi-manifest.yaml"), MINIMAL_MANIFEST).unwrap();
        // Don't create index.js

        let err = validate_package_structure(dir.path()).unwrap_err();
        assert!(err.to_string().contains("index.js"));
    }
}
