use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

// The manifest definition lives in the shared `kbi-manifest` crate.
pub use kbi_manifest::Manifest;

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

/// Parse and validate a manifest from a YAML string.
pub fn parse_manifest(yaml: &str) -> Result<Manifest> {
    Ok(kbi_manifest::parse(yaml)?)
}

/// Validate manifest field constraints.
pub fn validate_manifest(m: &Manifest) -> Result<()> {
    Ok(kbi_manifest::validate(m)?)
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

    // Check that the runtime entry file exists (remote servers have none).
    let entry_path = match manifest.runtime.entry.as_deref() {
        Some(entry) => {
            let path = package_dir.join(entry);
            if !path.exists() {
                bail!(
                    "runtime entry '{}' not found in package directory '{}'",
                    entry,
                    package_dir.display()
                );
            }
            path
        }
        None => package_dir.to_path_buf(),
    };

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
  transport: socket

trust:
  minimum_ring: 1
  network:
    mode: direct
    destinations:
      - "127.0.0.1/32"
    ports: [5432]
    protocols: [tcp]
  filesystem:
    state: true
    state_size_estimate: 50M

mcp:
  protocol_version: "2025-11-25"
  correlation: echo
  tools_list_changed: true

tools:
  - name: query
    description: "Execute a read-only SQL query."
  - name: analyze
    description: "Analyze results using LLM."
    sampling: true

sampling:
  tools_requiring_sampling:
    - analyze
  limits:
    max_tokens_per_call: 2000
    max_rounds_per_invocation: 3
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
  transport: stdio

trust:
  minimum_ring: 2
  network:
    mode: none
  filesystem:
    state: false

tools:
  - name: count
    description: "Count words."

resources:
  - uri: "skill://word-counter/SKILL.md"
"#;

    #[test]
    fn parse_full_manifest() {
        let m = parse_manifest(FULL_MANIFEST).unwrap();
        assert_eq!(m.name, "postgres");
        assert_eq!(m.version, "2.1.0");
        assert_eq!(m.trust.minimum_ring, 1);
        assert_eq!(m.trust.network.mode, kbi_manifest::NetworkMode::Direct);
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
        assert_eq!(m.trust.network.mode, kbi_manifest::NetworkMode::None);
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
  transport: socket
trust:
  minimum_ring: 2
  network:
    mode: direct
    destinations: ["10.0.0.0/8"]
resources:
  - uri: "skill://bad/SKILL.md"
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
  transport: socket
trust:
  minimum_ring: 1
  network:
    mode: none
"#;
        let err = parse_manifest(yaml).unwrap_err();
        assert!(err.to_string().contains("unknown variant"), "{err}");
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
