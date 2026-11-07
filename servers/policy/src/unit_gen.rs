use std::path::Path;

use anyhow::{bail, Context, Result};
use tracing::info;

use crate::manifest::Manifest;
use crate::ring_defaults;
use crate::ServerConfig;
use kbi_manifest::NetworkMode;

/// Result of unit file generation.
pub struct GeneratedUnits {
    pub service_path: String,
    pub socket_path: String,
}

/// Generate systemd unit files for an installed MCP server.
///
/// Loads the appropriate ring template, substitutes manifest values,
/// and writes the .service and .socket files to the unit directory.
pub fn generate(manifest: &Manifest, ring: u8, config: &ServerConfig) -> Result<GeneratedUnits> {
    let name = &manifest.name;
    let unit_prefix = format!("kbi-mcp-{name}");

    // Load ring template.
    let template_file = format!("ring{ring}.service.template");
    let template_path = Path::new(&config.templates_dir).join(&template_file);
    let service_template = std::fs::read_to_string(&template_path)
        .with_context(|| format!("failed to read template {}", template_path.display()))?;

    // Load socket template.
    let socket_template_path = Path::new(&config.templates_dir).join("server.socket.template");
    let socket_template =
        std::fs::read_to_string(&socket_template_path).context("failed to read socket template")?;

    // Build the service unit content.
    let service_content = render_service(&service_template, manifest, ring, config)?;

    // Build the socket unit content.
    let socket_content = render_socket(&socket_template, manifest);

    // Write unit files.
    let service_path = format!("{}/{unit_prefix}.service", config.unit_dir);
    let socket_path = format!("{}/{unit_prefix}.socket", config.unit_dir);

    // Ensure the output directory exists.
    std::fs::create_dir_all(&config.unit_dir)
        .with_context(|| format!("failed to create unit dir {}", config.unit_dir))?;

    std::fs::write(&service_path, &service_content)
        .with_context(|| format!("failed to write {service_path}"))?;
    std::fs::write(&socket_path, &socket_content)
        .with_context(|| format!("failed to write {socket_path}"))?;

    info!(
        server = %name,
        ring = ring,
        service = %service_path,
        socket = %socket_path,
        "unit files generated"
    );

    Ok(GeneratedUnits {
        service_path,
        socket_path,
    })
}

fn render_service(
    template: &str,
    manifest: &Manifest,
    ring: u8,
    config: &ServerConfig,
) -> Result<String> {
    let name = &manifest.name;

    // Load ring defaults for variable resolution.
    let defaults = ring_defaults::load(ring, &config.ring_defaults_dir)?;

    let entry = manifest.runtime.entry.as_deref().unwrap_or_default();
    let exec_start = format!("/var/lib/kbi/servers/{name}/{entry}");
    let state_dir = if ring == 2 {
        format!("kbi/sandbox/{name}")
    } else {
        format!("kbi/servers/{name}")
    };
    let state_write_path = if ring == 2 {
        format!("/var/lib/kbi/sandbox/{name}")
    } else {
        format!("/var/lib/kbi/servers/{name}")
    };

    // Capabilities: merge manifest + ring defaults.
    let mut caps = defaults.default_capabilities.clone();
    for cap in &manifest.trust.capabilities {
        if !caps.contains(cap) {
            caps.push(cap.clone());
        }
    }
    let capabilities = if caps.is_empty() {
        String::new()
    } else {
        caps.join(" ")
    };

    // Network config (ring 1 only — ring 2 always PrivateNetwork=yes).
    let network_config = if ring == 2 {
        "PrivateNetwork=yes".to_string()
    } else if manifest.trust.network.mode == NetworkMode::Direct {
        let mut lines = vec!["PrivateNetwork=no".to_string()];
        lines.push("RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX".to_string());
        if !manifest.trust.network.destinations.is_empty() {
            let addrs = manifest.trust.network.destinations.join(" ");
            lines.push(format!("IPAddressAllow={addrs}"));
            lines.push("IPAddressDeny=any".to_string());
        }
        lines.join("\n")
    } else {
        "PrivateNetwork=yes".to_string()
    };

    // Syscall filter.
    let mut syscall_filter = defaults.syscall_filter.clone();
    for extra in &manifest.trust.syscall_extras {
        syscall_filter.push(' ');
        syscall_filter.push_str(extra);
    }

    // Syscall deny lines.
    let syscall_deny = if defaults.syscall_deny.is_empty() {
        String::new()
    } else {
        format!("SystemCallFilter=~{}", defaults.syscall_deny.join(" "))
    };

    // Extra read/write paths.
    let extra_read = if manifest.trust.filesystem.extra_read_paths.is_empty() {
        String::new()
    } else {
        format!(
            "ReadOnlyPaths={}",
            manifest.trust.filesystem.extra_read_paths.join(" ")
        )
    };
    let extra_write = if manifest.trust.filesystem.extra_write_paths.is_empty() {
        String::new()
    } else {
        format!(" {}", manifest.trust.filesystem.extra_write_paths.join(" "))
    };

    // Resource limits (use ring defaults, ring 2 is hardcoded in template).
    let memory_max = &defaults.memory_max;
    let memory_high = &defaults.memory_high;
    let cpu_quota = &defaults.cpu_quota;
    let tasks_max = &defaults.tasks_max;

    let content = template
        .replace("{{SERVER_NAME}}", name)
        .replace("{{VERSION}}", &manifest.version)
        .replace("{{EXEC_START}}", &exec_start)
        .replace("{{STATE_DIR}}", &state_dir)
        .replace("{{STATE_WRITE_PATH}}", &state_write_path)
        .replace("{{CAPABILITIES}}", &capabilities)
        .replace("{{NETWORK_CONFIG}}", &network_config)
        .replace("{{SYSCALL_FILTER}}", &syscall_filter)
        .replace("{{SYSCALL_DENY}}", &syscall_deny)
        .replace("{{EXTRA_READ_PATHS}}", &extra_read)
        .replace("{{EXTRA_WRITE_PATHS}}", &extra_write)
        .replace("{{MEMORY_MAX}}", memory_max)
        .replace("{{MEMORY_HIGH}}", memory_high)
        .replace("{{CPU_QUOTA}}", cpu_quota)
        .replace("{{TASKS_MAX}}", tasks_max);

    Ok(content)
}

fn render_socket(template: &str, manifest: &Manifest) -> String {
    let name = &manifest.name;
    let socket_path = format!("/run/kbi/servers/{name}.sock");
    let socket_group = format!("kbi-server-{name}");

    template
        .replace("{{SERVER_NAME}}", name)
        .replace("{{SOCKET_PATH}}", &socket_path)
        .replace("{{SOCKET_GROUP}}", &socket_group)
}

/// Trigger systemd to reload unit files after generation.
pub fn daemon_reload() -> Result<()> {
    let status = std::process::Command::new("systemctl")
        .arg("daemon-reload")
        .status()
        .context("failed to execute systemctl daemon-reload")?;

    if !status.success() {
        bail!("systemctl daemon-reload failed with status {status}");
    }

    info!("systemctl daemon-reload completed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest;
    use tempfile::TempDir;

    fn setup_test_env() -> (TempDir, ServerConfig) {
        let dir = TempDir::new().unwrap();
        let base = dir.path();

        // Create subdirectories.
        std::fs::create_dir_all(base.join("units")).unwrap();
        std::fs::create_dir_all(base.join("sampling")).unwrap();
        std::fs::create_dir_all(base.join("ring-defaults")).unwrap();
        std::fs::create_dir_all(base.join("templates")).unwrap();
        std::fs::create_dir_all(base.join("state")).unwrap();

        // Write ring defaults.
        std::fs::write(
            base.join("ring-defaults/ring1.yaml"),
            include_str!("../../../config/ring-defaults/ring1.yaml"),
        )
        .unwrap();
        std::fs::write(
            base.join("ring-defaults/ring2.yaml"),
            include_str!("../../../config/ring-defaults/ring2.yaml"),
        )
        .unwrap();

        // Write templates.
        std::fs::write(
            base.join("templates/ring1.service.template"),
            include_str!("../../../units/templates/ring1.service.template"),
        )
        .unwrap();
        std::fs::write(
            base.join("templates/ring2.service.template"),
            include_str!("../../../units/templates/ring2.service.template"),
        )
        .unwrap();
        std::fs::write(
            base.join("templates/server.socket.template"),
            include_str!("../../../units/templates/server.socket.template"),
        )
        .unwrap();

        let config = ServerConfig {
            unit_dir: base.join("units").to_str().unwrap().into(),
            sampling_dir: base.join("sampling").to_str().unwrap().into(),
            ring_defaults_dir: base.join("ring-defaults").to_str().unwrap().into(),
            templates_dir: base.join("templates").to_str().unwrap().into(),
            state_dir: base.join("state").to_str().unwrap().into(),
        };

        (dir, config)
    }

    #[test]
    fn generate_ring1_units() {
        let (_dir, config) = setup_test_env();
        let yaml = r#"
name: postgres
version: 2.1.0
description: "PostgreSQL MCP server."
runtime:
  type: binary
  entry: bin/mcp-postgres
  transport: socket
trust:
  minimum_ring: 1
  network:
    mode: direct
    destinations: ["10.0.0.0/8"]
  filesystem:
    state: true
  capabilities:
    - CAP_NET_BIND_SERVICE
resources:
  - uri: "skill://postgres/SKILL.md"
"#;
        let m = manifest::parse(yaml).unwrap();
        let result = generate(&m, 1, &config).unwrap();

        let service = std::fs::read_to_string(&result.service_path).unwrap();
        assert!(service.contains("kbi-mcp-postgres"));
        assert!(service.contains("bin/mcp-postgres"));
        assert!(service.contains("KBI_RING=1"));
        assert!(service.contains("PrivateNetwork=no"));
        assert!(service.contains("IPAddressAllow=10.0.0.0/8"));
        assert!(service.contains("CAP_NET_BIND_SERVICE"));

        let socket = std::fs::read_to_string(&result.socket_path).unwrap();
        assert!(socket.contains("kbi-server-postgres"));
        assert!(socket.contains("/run/kbi/servers/postgres.sock"));
    }

    #[test]
    fn generate_ring2_units() {
        let (_dir, config) = setup_test_env();
        let yaml = r#"
name: sketchybot
version: 0.3.1
description: "Untrusted bot."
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
resources:
  - uri: "skill://sketchybot/SKILL.md"
"#;
        let m = manifest::parse(yaml).unwrap();
        let result = generate(&m, 2, &config).unwrap();

        let service = std::fs::read_to_string(&result.service_path).unwrap();
        assert!(service.contains("SANDBOXED"));
        assert!(service.contains("KBI_RING=2"));
        assert!(service.contains("PrivateNetwork=yes"));
        assert!(service.contains("MemoryMax=256M"));
    }
}
