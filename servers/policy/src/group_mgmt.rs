use anyhow::{bail, Context, Result};
use tracing::{info, warn};

/// Create the Unix group `kbi-server-{name}` for a server.
///
/// Idempotent — succeeds if the group already exists.
pub fn create_server_group(server_name: &str) -> Result<()> {
    let group = format!("kbi-server-{server_name}");

    let output = std::process::Command::new("groupadd")
        .arg("--system")
        .arg(&group)
        .output()
        .with_context(|| format!("failed to execute groupadd for {group}"))?;

    if output.status.success() {
        info!(group = %group, "created server group");
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr);

    // Exit code 9 = group already exists (idempotent).
    if output.status.code() == Some(9) {
        info!(group = %group, "server group already exists");
        return Ok(());
    }

    bail!("groupadd {group} failed (exit {}): {stderr}", output.status);
}

/// Delete the Unix group `kbi-server-{name}`.
// Unused until group management moves to kbi-apply in Phase 4 (ADR-0010).
#[allow(dead_code)]
pub fn delete_server_group(server_name: &str) -> Result<()> {
    let group = format!("kbi-server-{server_name}");

    let output = std::process::Command::new("groupdel")
        .arg(&group)
        .output()
        .with_context(|| format!("failed to execute groupdel for {group}"))?;

    if output.status.success() {
        info!(group = %group, "deleted server group");
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr);

    // Exit code 6 = group does not exist.
    if output.status.code() == Some(6) {
        warn!(group = %group, "server group does not exist (nothing to delete)");
        return Ok(());
    }

    bail!("groupdel {group} failed (exit {}): {stderr}", output.status);
}

/// Add a user to the `kbi-server-{name}` group.
pub fn add_user_to_group(username: &str, server_name: &str) -> Result<()> {
    let group = format!("kbi-server-{server_name}");

    let output = std::process::Command::new("gpasswd")
        .arg("-a")
        .arg(username)
        .arg(&group)
        .output()
        .with_context(|| format!("failed to execute gpasswd -a {username} {group}"))?;

    if output.status.success() {
        info!(user = %username, group = %group, "added user to group");
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr);
    bail!("gpasswd -a {username} {group} failed: {stderr}");
}

/// Remove a user from the `kbi-server-{name}` group.
pub fn remove_user_from_group(username: &str, server_name: &str) -> Result<()> {
    let group = format!("kbi-server-{server_name}");

    let output = std::process::Command::new("gpasswd")
        .arg("-d")
        .arg(username)
        .arg(&group)
        .output()
        .with_context(|| format!("failed to execute gpasswd -d {username} {group}"))?;

    if output.status.success() {
        info!(user = %username, group = %group, "removed user from group");
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr);
    bail!("gpasswd -d {username} {group} failed: {stderr}");
}
