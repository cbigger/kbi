use anyhow::{Context, Result};
use serde_json::{json, Value};
use tracing::info;

use crate::package;
use crate::repository;
use crate::skill_stub;
use crate::ServerConfig;

/// Return MCP tool definitions for the registry server.
pub fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "install",
            "description": "Install an MCP server package from a local path. Validates the package, copies it to the registry, and generates a SKILL.md stub if missing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": {
                        "type": "string",
                        "description": "Path to the package directory."
                    }
                },
                "required": ["source"]
            }
        }),
        json!({
            "name": "uninstall",
            "description": "Remove an installed MCP server package from the registry.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "server_name": {
                        "type": "string",
                        "description": "Name of the server to uninstall."
                    }
                },
                "required": ["server_name"]
            }
        }),
        json!({
            "name": "search",
            "description": "Search installed packages by name or description.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Search query to match against package name and description."
                    }
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "get_manifest",
            "description": "Return the kbi-manifest.yaml contents for an installed server.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "server_name": {
                        "type": "string",
                        "description": "Name of the server."
                    }
                },
                "required": ["server_name"]
            }
        }),
        json!({
            "name": "list_installed",
            "description": "List all installed MCP server packages with name, version, and description.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "update",
            "description": "Update an installed server package from a new source. Validates and replaces the existing package.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "server_name": {
                        "type": "string",
                        "description": "Name of the server to update."
                    },
                    "source": {
                        "type": "string",
                        "description": "Path to the new package directory."
                    }
                },
                "required": ["server_name", "source"]
            }
        }),
        json!({
            "name": "validate_package",
            "description": "Validate a package without installing it. Checks manifest schema, required fields, entry file presence, and SKILL.md.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": {
                        "type": "string",
                        "description": "Path to the package directory to validate."
                    }
                },
                "required": ["source"]
            }
        }),
    ]
}

/// Install a package into the registry.
pub fn handle_install(args: &Value, config: &ServerConfig) -> Result<String> {
    let source = args.get("source")
        .and_then(|v| v.as_str())
        .context("missing source argument")?;

    info!(source = %source, "installing package");

    let info = repository::install_package(source, &config.registry_dir)?;
    let stub_generated = !info.has_skill_md;

    // Generate SKILL.md stub if missing.
    if stub_generated {
        skill_stub::ensure_skill_md(&info.package_dir, &info.manifest)?;
    }

    write_audit_entry(config, &json!({
        "action": "install",
        "server": info.manifest.name,
        "version": info.manifest.version,
        "source": source,
        "skill_stub_generated": stub_generated,
    }));

    let manifest_yaml = std::fs::read_to_string(info.package_dir.join("kbi-manifest.yaml"))
        .unwrap_or_else(|_| String::new());

    Ok(format!(
        "Installed '{}' v{} to {}\n  SKILL.md: {}\n\nManifest:\n{}",
        info.manifest.name,
        info.manifest.version,
        info.package_dir.display(),
        if stub_generated { "auto-generated stub" } else { "provided by package" },
        manifest_yaml,
    ))
}

/// Uninstall a package from the registry.
pub fn handle_uninstall(args: &Value, config: &ServerConfig) -> Result<String> {
    let server_name = args.get("server_name")
        .and_then(|v| v.as_str())
        .context("missing server_name argument")?;

    info!(server = %server_name, "uninstalling package");

    repository::remove_package(server_name, &config.registry_dir)?;

    write_audit_entry(config, &json!({
        "action": "uninstall",
        "server": server_name,
    }));

    Ok(format!("Uninstalled '{server_name}'"))
}

/// Search installed packages by name or description.
pub fn handle_search(args: &Value, config: &ServerConfig) -> Result<String> {
    let query = args.get("query")
        .and_then(|v| v.as_str())
        .context("missing query argument")?;

    let query_lower = query.to_lowercase();
    let packages = repository::list_packages(&config.registry_dir)?;

    let matches: Vec<_> = packages
        .iter()
        .filter(|p| {
            p.manifest.name.to_lowercase().contains(&query_lower)
                || p.manifest.description.to_lowercase().contains(&query_lower)
        })
        .collect();

    if matches.is_empty() {
        return Ok(format!("No packages matching '{query}'"));
    }

    let mut out = format!("Found {} package(s) matching '{query}':\n", matches.len());
    for p in &matches {
        out.push_str(&format!(
            "\n  {} v{} (ring >= {})\n    {}\n",
            p.manifest.name,
            p.manifest.version,
            p.manifest.trust.minimum_ring,
            p.manifest.description,
        ));
    }

    Ok(out)
}

/// Return the manifest YAML for an installed server.
pub fn handle_get_manifest(args: &Value, config: &ServerConfig) -> Result<String> {
    let server_name = args.get("server_name")
        .and_then(|v| v.as_str())
        .context("missing server_name argument")?;

    let info = repository::get_package(server_name, &config.registry_dir)?;
    let manifest_path = info.package_dir.join("kbi-manifest.yaml");

    std::fs::read_to_string(&manifest_path)
        .with_context(|| format!("failed to read manifest at {}", manifest_path.display()))
}

/// List all installed packages.
pub fn handle_list_installed(config: &ServerConfig) -> Result<String> {
    let packages = repository::list_packages(&config.registry_dir)?;

    if packages.is_empty() {
        return Ok("No packages installed.".into());
    }

    let mut out = format!("{} package(s) installed:\n", packages.len());
    for p in &packages {
        out.push_str(&format!(
            "\n  {} v{} (ring >= {})\n    {}\n",
            p.manifest.name,
            p.manifest.version,
            p.manifest.trust.minimum_ring,
            p.manifest.description,
        ));
    }

    Ok(out)
}

/// Update an installed package with a new version.
pub fn handle_update(args: &Value, config: &ServerConfig) -> Result<String> {
    let server_name = args.get("server_name")
        .and_then(|v| v.as_str())
        .context("missing server_name argument")?;
    let source = args.get("source")
        .and_then(|v| v.as_str())
        .context("missing source argument")?;

    // Verify the package is currently installed.
    repository::get_package(server_name, &config.registry_dir)?;

    // Validate new source matches the same server name.
    let new_info = package::validate_package_structure(std::path::Path::new(source))?;
    if new_info.manifest.name != server_name {
        anyhow::bail!(
            "source package name '{}' does not match server_name '{}'",
            new_info.manifest.name,
            server_name
        );
    }

    info!(server = %server_name, source = %source, "updating package");

    // Install replaces existing.
    let info = repository::install_package(source, &config.registry_dir)?;

    if !info.has_skill_md {
        skill_stub::ensure_skill_md(&info.package_dir, &info.manifest)?;
    }

    write_audit_entry(config, &json!({
        "action": "update",
        "server": server_name,
        "version": info.manifest.version,
        "source": source,
    }));

    Ok(format!(
        "Updated '{}' to v{}",
        info.manifest.name, info.manifest.version
    ))
}

/// Validate a package without installing it.
pub fn handle_validate_package(args: &Value) -> Result<String> {
    let source = args.get("source")
        .and_then(|v| v.as_str())
        .context("missing source argument")?;

    let source_path = std::path::Path::new(source);
    let info = package::validate_package_structure(source_path)?;

    let mut out = format!(
        "Package '{}' v{} is valid.\n",
        info.manifest.name, info.manifest.version
    );
    out.push_str(&format!("  Runtime: {} ({})\n", info.manifest.runtime.runtime_type, info.manifest.runtime.entry.as_deref().unwrap_or("none")));
    out.push_str(&format!("  Minimum ring: {}\n", info.manifest.trust.minimum_ring));
    out.push_str(&format!("  Tools: {}\n", info.manifest.tools.len()));
    out.push_str(&format!("  SKILL.md: {}\n",
        if info.has_skill_md { "present" } else { "missing (will be auto-generated on install)" }
    ));

    Ok(out)
}

/// Append a JSON line to the audit log (best-effort).
fn write_audit_entry(config: &ServerConfig, entry: &Value) {
    let audit_path = format!("{}/audit.log", config.state_dir);
    let _ = std::fs::create_dir_all(&config.state_dir);

    let mut line = serde_json::to_string(entry).unwrap_or_default();
    line.push('\n');

    if let Err(e) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&audit_path)
        .and_then(|mut f| {
            use std::io::Write;
            f.write_all(line.as_bytes())
        })
    {
        tracing::warn!(error = %e, "failed to write audit entry");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const MANIFEST: &str = r#"
name: test-server
version: 1.0.0
description: "A test server for testing."
runtime:
  type: binary
  entry: bin/server
  transport: socket
trust:
  minimum_ring: 1
  network:
    mode: none
tools:
  - name: hello
    description: "Say hello."
resources:
  - uri: "skill://test-server/SKILL.md"
"#;

    fn setup() -> (tempfile::TempDir, tempfile::TempDir, ServerConfig) {
        let src = tempfile::tempdir().unwrap();
        let registry = tempfile::tempdir().unwrap();

        // Create source package.
        fs::write(src.path().join("kbi-manifest.yaml"), MANIFEST).unwrap();
        fs::create_dir_all(src.path().join("bin")).unwrap();
        fs::write(src.path().join("bin/server"), "#!/bin/sh\necho hello").unwrap();

        let config = ServerConfig {
            registry_dir: registry.path().to_str().unwrap().into(),
            state_dir: registry.path().join("state").to_str().unwrap().into(),
        };

        (src, registry, config)
    }

    #[test]
    fn tool_definitions_count() {
        let defs = tool_definitions();
        assert_eq!(defs.len(), 7);
        let names: Vec<&str> = defs.iter().filter_map(|d| d["name"].as_str()).collect();
        assert!(names.contains(&"install"));
        assert!(names.contains(&"uninstall"));
        assert!(names.contains(&"search"));
        assert!(names.contains(&"get_manifest"));
        assert!(names.contains(&"list_installed"));
        assert!(names.contains(&"update"));
        assert!(names.contains(&"validate_package"));
    }

    #[test]
    fn install_and_list() {
        let (src, _registry, config) = setup();

        let result = handle_install(
            &json!({ "source": src.path().to_str().unwrap() }),
            &config,
        )
        .unwrap();
        assert!(result.contains("Installed 'test-server'"));
        assert!(result.contains("auto-generated stub"));

        let result = handle_list_installed(&config).unwrap();
        assert!(result.contains("test-server"));
        assert!(result.contains("1 package(s)"));
    }

    #[test]
    fn install_and_uninstall() {
        let (src, _registry, config) = setup();

        handle_install(
            &json!({ "source": src.path().to_str().unwrap() }),
            &config,
        )
        .unwrap();

        let result = handle_uninstall(
            &json!({ "server_name": "test-server" }),
            &config,
        )
        .unwrap();
        assert!(result.contains("Uninstalled"));

        let result = handle_list_installed(&config).unwrap();
        assert!(result.contains("No packages installed"));
    }

    #[test]
    fn search_packages() {
        let (src, _registry, config) = setup();

        handle_install(
            &json!({ "source": src.path().to_str().unwrap() }),
            &config,
        )
        .unwrap();

        let result = handle_search(&json!({ "query": "test" }), &config).unwrap();
        assert!(result.contains("test-server"));

        let result = handle_search(&json!({ "query": "nonexistent" }), &config).unwrap();
        assert!(result.contains("No packages matching"));
    }

    #[test]
    fn get_manifest_returns_yaml() {
        let (src, _registry, config) = setup();

        handle_install(
            &json!({ "source": src.path().to_str().unwrap() }),
            &config,
        )
        .unwrap();

        let result = handle_get_manifest(
            &json!({ "server_name": "test-server" }),
            &config,
        )
        .unwrap();
        assert!(result.contains("name: test-server"));
        assert!(result.contains("version: 1.0.0"));
    }

    #[test]
    fn validate_package_ok() {
        let (src, _registry, _config) = setup();

        let result = handle_validate_package(
            &json!({ "source": src.path().to_str().unwrap() }),
        )
        .unwrap();
        assert!(result.contains("is valid"));
        assert!(result.contains("SKILL.md: missing"));
    }

    #[test]
    fn validate_package_with_skill() {
        let (src, _registry, _config) = setup();
        fs::write(src.path().join("SKILL.md"), "# Test\n").unwrap();

        let result = handle_validate_package(
            &json!({ "source": src.path().to_str().unwrap() }),
        )
        .unwrap();
        assert!(result.contains("SKILL.md: present"));
    }

    #[test]
    fn update_package() {
        let (src, _registry, config) = setup();

        handle_install(
            &json!({ "source": src.path().to_str().unwrap() }),
            &config,
        )
        .unwrap();

        let result = handle_update(
            &json!({ "server_name": "test-server", "source": src.path().to_str().unwrap() }),
            &config,
        )
        .unwrap();
        assert!(result.contains("Updated 'test-server'"));
    }

    #[test]
    fn update_name_mismatch() {
        let (src, _registry, config) = setup();

        handle_install(
            &json!({ "source": src.path().to_str().unwrap() }),
            &config,
        )
        .unwrap();

        let err = handle_update(
            &json!({ "server_name": "wrong-name", "source": src.path().to_str().unwrap() }),
            &config,
        )
        .unwrap_err();
        assert!(err.to_string().contains("not installed"));
    }
}
