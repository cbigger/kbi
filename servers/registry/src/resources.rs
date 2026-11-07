use serde_json::{json, Value};

use crate::repository;
use crate::ServerConfig;

const SKILL_MD: &str = include_str!("skill.md");

/// Return MCP resource definitions for the registry server.
pub fn resource_definitions() -> Vec<Value> {
    vec![
        json!({
            "uri": "skill://registry/SKILL.md",
            "name": "Registry Server Skill Guide",
            "mimeType": "text/markdown",
            "description": "Usage guide and tool reference for the KBI registry server.",
        }),
        json!({
            "uri": "registry://catalog",
            "name": "Package Catalog",
            "mimeType": "application/json",
            "description": "JSON list of all installed MCP server packages.",
        }),
        json!({
            "uri": "registry://installed",
            "name": "Installed Servers",
            "mimeType": "text/plain",
            "description": "Summary of installed servers with versions and ring levels.",
        }),
    ]
}

/// Read a resource by URI.
pub fn read_resource(uri: &str, config: &ServerConfig) -> Option<String> {
    match uri {
        "skill://registry/SKILL.md" => Some(SKILL_MD.to_string()),
        "registry://catalog" => Some(read_catalog(config)),
        "registry://installed" => Some(read_installed_summary(config)),
        _ => None,
    }
}

fn read_catalog(config: &ServerConfig) -> String {
    let packages = match repository::list_packages(&config.registry_dir) {
        Ok(p) => p,
        Err(e) => return format!("{{\"error\": \"{e}\"}}"),
    };

    let entries: Vec<Value> = packages
        .iter()
        .map(|p| {
            json!({
                "name": p.manifest.name,
                "version": p.manifest.version,
                "description": p.manifest.description,
                "minimum_ring": p.manifest.trust.minimum_ring,
                "tools": p.manifest.tools.len(),
                "has_skill_md": p.has_skill_md,
            })
        })
        .collect();

    serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".into())
}

fn read_installed_summary(config: &ServerConfig) -> String {
    let packages = match repository::list_packages(&config.registry_dir) {
        Ok(p) => p,
        Err(e) => return format!("Error: {e}"),
    };

    if packages.is_empty() {
        return "No packages installed.".into();
    }

    let mut out = format!("{} package(s) installed:\n", packages.len());
    for p in &packages {
        out.push_str(&format!(
            "  {} v{} (ring >= {}) — {}\n",
            p.manifest.name,
            p.manifest.version,
            p.manifest.trust.minimum_ring,
            p.manifest.description,
        ));
    }
    out
}
