use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use tracing::info;

use crate::group_mgmt;
use crate::manifest;
use crate::sampling_profile;
use crate::unit_gen;
use crate::ServerConfig;

/// Return MCP tool definitions for the policy server.
pub fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "create_profile",
            "description": "Create security profile for an MCP server from its manifest. Generates systemd unit files, sampling profile, and Unix group.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "manifest_yaml": {
                        "type": "string",
                        "description": "Contents of the kbi-manifest.yaml file."
                    },
                    "ring": {
                        "type": "integer",
                        "description": "Trust ring to assign (0, 1, or 2). Must be >= manifest's minimum_ring."
                    }
                },
                "required": ["manifest_yaml", "ring"]
            }
        }),
        json!({
            "name": "set_trust_level",
            "description": "Change a server's trust ring level. Regenerates unit files with new sandbox parameters.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "server_name": { "type": "string", "description": "Server to modify." },
                    "ring": { "type": "integer", "description": "New ring level (0, 1, or 2)." },
                    "manifest_yaml": { "type": "string", "description": "Server's kbi-manifest.yaml contents." }
                },
                "required": ["server_name", "ring", "manifest_yaml"]
            }
        }),
        json!({
            "name": "grant_permission",
            "description": "Grant an agent access to an MCP server by adding the agent's user to the server's Unix group.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "username": { "type": "string", "description": "Agent Unix username (e.g. agent-claude-work)." },
                    "server_name": { "type": "string", "description": "Server to grant access to." }
                },
                "required": ["username", "server_name"]
            }
        }),
        json!({
            "name": "revoke_permission",
            "description": "Revoke an agent's access to an MCP server by removing the agent's user from the server's Unix group.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "username": { "type": "string", "description": "Agent Unix username." },
                    "server_name": { "type": "string", "description": "Server to revoke access from." }
                },
                "required": ["username", "server_name"]
            }
        }),
        json!({
            "name": "audit",
            "description": "Return recent policy decision audit log entries.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "description": "Max entries to return. Default 50." }
                }
            }
        }),
        json!({
            "name": "get_sampling_profile",
            "description": "Read and return the sampling profile JSON for a server.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "server_name": { "type": "string", "description": "Server name." }
                },
                "required": ["server_name"]
            }
        }),
    ]
}

/// Create a full security profile for a server.
pub fn handle_create_profile(args: &Value, config: &ServerConfig) -> Result<String> {
    let manifest_yaml = args
        .get("manifest_yaml")
        .and_then(|v| v.as_str())
        .context("missing manifest_yaml argument")?;

    let ring = args
        .get("ring")
        .and_then(|v| v.as_u64())
        .context("missing ring argument")? as u8;

    let m = manifest::parse(manifest_yaml)?;

    // Validate ring >= minimum_ring.
    if ring < m.trust.minimum_ring {
        bail!(
            "ring {} is below manifest minimum_ring {} for '{}'",
            ring,
            m.trust.minimum_ring,
            m.name
        );
    }

    info!(server = %m.name, ring = ring, "creating security profile");

    // 1. Create Unix group.
    group_mgmt::create_server_group(&m.name)?;

    // 2. Generate unit files.
    let units = unit_gen::generate(&m, ring, config)?;

    // 3. Generate sampling profile.
    let profile_path = sampling_profile::generate(&m, ring, config)?;

    // 4. Trigger daemon-reload (best-effort — may fail in test environments).
    if let Err(e) = unit_gen::daemon_reload() {
        tracing::warn!(error = %e, "daemon-reload failed (expected in non-systemd environments)");
    }

    // 5. Write audit entry.
    write_audit_entry(
        config,
        &json!({
            "action": "create_profile",
            "server": m.name,
            "ring": ring,
            "service_path": units.service_path,
            "socket_path": units.socket_path,
            "profile_path": profile_path,
        }),
    );

    Ok(format!(
        "Profile created for '{}' (ring {}):\n  service: {}\n  socket: {}\n  sampling: {}",
        m.name, ring, units.service_path, units.socket_path, profile_path
    ))
}

/// Change a server's trust ring level.
pub fn handle_set_trust_level(args: &Value, config: &ServerConfig) -> Result<String> {
    let server_name = args
        .get("server_name")
        .and_then(|v| v.as_str())
        .context("missing server_name")?;
    let ring = args
        .get("ring")
        .and_then(|v| v.as_u64())
        .context("missing ring")? as u8;
    let manifest_yaml = args
        .get("manifest_yaml")
        .and_then(|v| v.as_str())
        .context("missing manifest_yaml")?;

    let m = manifest::parse(manifest_yaml)?;
    if m.name != server_name {
        bail!(
            "manifest name '{}' does not match server_name '{}'",
            m.name,
            server_name
        );
    }
    if ring < m.trust.minimum_ring {
        bail!(
            "ring {} is below manifest minimum_ring {}",
            ring,
            m.trust.minimum_ring
        );
    }

    info!(server = %server_name, ring = ring, "changing trust level");

    let units = unit_gen::generate(&m, ring, config)?;
    let profile_path = sampling_profile::generate(&m, ring, config)?;

    if let Err(e) = unit_gen::daemon_reload() {
        tracing::warn!(error = %e, "daemon-reload failed");
    }

    write_audit_entry(
        config,
        &json!({
            "action": "set_trust_level",
            "server": server_name,
            "ring": ring,
            "service_path": units.service_path,
            "socket_path": units.socket_path,
            "profile_path": profile_path,
        }),
    );

    Ok(format!(
        "Trust level for '{server_name}' set to ring {ring}"
    ))
}

/// Grant an agent access to a server.
pub fn handle_grant_permission(args: &Value) -> Result<String> {
    let username = args
        .get("username")
        .and_then(|v| v.as_str())
        .context("missing username")?;
    let server_name = args
        .get("server_name")
        .and_then(|v| v.as_str())
        .context("missing server_name")?;

    group_mgmt::add_user_to_group(username, server_name)?;

    Ok(format!("Granted '{username}' access to '{server_name}'"))
}

/// Revoke an agent's access to a server.
pub fn handle_revoke_permission(args: &Value) -> Result<String> {
    let username = args
        .get("username")
        .and_then(|v| v.as_str())
        .context("missing username")?;
    let server_name = args
        .get("server_name")
        .and_then(|v| v.as_str())
        .context("missing server_name")?;

    group_mgmt::remove_user_from_group(username, server_name)?;

    Ok(format!("Revoked '{username}' access from '{server_name}'"))
}

/// Return recent audit log entries.
pub fn handle_audit(config: &ServerConfig) -> Result<String> {
    let audit_path = format!("{}/audit.log", config.state_dir);
    match std::fs::read_to_string(&audit_path) {
        Ok(content) => {
            // Return the last 50 lines.
            let lines: Vec<&str> = content.lines().collect();
            let start = if lines.len() > 50 {
                lines.len() - 50
            } else {
                0
            };
            Ok(lines[start..].join("\n"))
        }
        Err(_) => Ok("No audit entries yet.".into()),
    }
}

/// Read and return a server's sampling profile.
pub fn handle_get_sampling_profile(args: &Value, config: &ServerConfig) -> Result<String> {
    let server_name = args
        .get("server_name")
        .and_then(|v| v.as_str())
        .context("missing server_name")?;

    let path = format!("{}/{server_name}.json", config.sampling_dir);
    let content = std::fs::read_to_string(&path)
        .with_context(|| format!("sampling profile not found at {path}"))?;

    Ok(content)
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
