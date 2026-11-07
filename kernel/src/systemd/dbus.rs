use anyhow::{Context, Result};
use tracing::{debug, info};
use zbus::zvariant::OwnedObjectPath;
use zbus::Connection;

const SYSTEMD_DEST: &str = "org.freedesktop.systemd1";
const SYSTEMD_PATH: &str = "/org/freedesktop/systemd1";
const MANAGER_IFACE: &str = "org.freedesktop.systemd1.Manager";
const UNIT_IFACE: &str = "org.freedesktop.systemd1.Unit";
const PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";

/// One entry of the manager's ListUnits reply: (name, description, load_state,
/// active_state, sub_state, following, unit_path, job_id, job_type, job_path).
type ListUnitsEntry = (
    String,
    String,
    String,
    String,
    String,
    String,
    OwnedObjectPath,
    u32,
    String,
    OwnedObjectPath,
);

/// Summary info for a systemd unit.
#[derive(Debug, Clone)]
pub struct UnitInfo {
    pub name: String,
    pub active_state: String,
    pub sub_state: String,
}

/// Client for managing systemd units over D-Bus.
pub struct SystemdClient {
    connection: Connection,
    unit_prefix: String,
}

impl SystemdClient {
    /// Connect to the system D-Bus.
    pub async fn connect(unit_prefix: &str) -> Result<Self> {
        let connection = Connection::system()
            .await
            .context("failed to connect to system D-Bus")?;

        info!("connected to system D-Bus");

        Ok(Self {
            connection,
            unit_prefix: unit_prefix.to_string(),
        })
    }

    /// Get a reference to the underlying zbus connection (for event subscription).
    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Get the configured unit prefix.
    pub fn unit_prefix(&self) -> &str {
        &self.unit_prefix
    }

    /// Start a systemd unit.
    pub async fn start_unit(&self, unit_name: &str) -> Result<()> {
        let proxy = self.manager_proxy().await?;
        let _path: OwnedObjectPath = proxy
            .call("StartUnit", &(unit_name, "replace"))
            .await
            .with_context(|| format!("failed to start unit: {unit_name}"))?;
        debug!(unit = unit_name, "started unit");
        Ok(())
    }

    /// Stop a systemd unit.
    pub async fn stop_unit(&self, unit_name: &str) -> Result<()> {
        let proxy = self.manager_proxy().await?;
        let _path: OwnedObjectPath = proxy
            .call("StopUnit", &(unit_name, "replace"))
            .await
            .with_context(|| format!("failed to stop unit: {unit_name}"))?;
        debug!(unit = unit_name, "stopped unit");
        Ok(())
    }

    /// Restart a systemd unit.
    pub async fn restart_unit(&self, unit_name: &str) -> Result<()> {
        let proxy = self.manager_proxy().await?;
        let _path: OwnedObjectPath = proxy
            .call("RestartUnit", &(unit_name, "replace"))
            .await
            .with_context(|| format!("failed to restart unit: {unit_name}"))?;
        debug!(unit = unit_name, "restarted unit");
        Ok(())
    }

    /// Enable a systemd unit for automatic startup.
    pub async fn enable_unit(&self, unit_name: &str) -> Result<()> {
        let proxy = self.manager_proxy().await?;
        let files: Vec<&str> = vec![unit_name];
        let _result: (bool, Vec<(String, String, String)>) = proxy
            .call("EnableUnitFiles", &(files, false, false))
            .await
            .with_context(|| format!("failed to enable unit: {unit_name}"))?;
        debug!(unit = unit_name, "enabled unit");
        Ok(())
    }

    /// Disable a systemd unit.
    pub async fn disable_unit(&self, unit_name: &str) -> Result<()> {
        let proxy = self.manager_proxy().await?;
        let files: Vec<&str> = vec![unit_name];
        let _result: Vec<(String, String, String)> = proxy
            .call("DisableUnitFiles", &(files, false))
            .await
            .with_context(|| format!("failed to disable unit: {unit_name}"))?;
        debug!(unit = unit_name, "disabled unit");
        Ok(())
    }

    /// Reload the systemd daemon configuration (after unit file changes).
    pub async fn daemon_reload(&self) -> Result<()> {
        let proxy = self.manager_proxy().await?;
        proxy
            .call::<_, _, ()>("Reload", &())
            .await
            .context("failed to reload systemd daemon")?;
        debug!("systemd daemon-reload complete");
        Ok(())
    }

    /// Get the ActiveState of a unit ("active", "inactive", "failed", etc).
    pub async fn get_unit_state(&self, unit_name: &str) -> Result<String> {
        let unit_path = self.get_unit_path(unit_name).await?;

        let proxy = zbus::Proxy::new(
            &self.connection,
            SYSTEMD_DEST,
            unit_path.as_str(),
            PROPS_IFACE,
        )
        .await?;

        let state: zbus::zvariant::OwnedValue = proxy
            .call("Get", &(UNIT_IFACE, "ActiveState"))
            .await
            .with_context(|| format!("failed to get state for unit: {unit_name}"))?;

        let state_str: String = state
            .try_into()
            .context("failed to parse ActiveState as string")?;
        Ok(state_str)
    }

    /// List all KBI-related units (matching the configured prefix).
    pub async fn list_kbi_units(&self) -> Result<Vec<UnitInfo>> {
        let proxy = self.manager_proxy().await?;

        // ListUnits returns a complex tuple array.
        // Each entry: (name, description, load_state, active_state, sub_state,
        //              following, unit_path, job_id, job_type, job_path)
        let units: Vec<ListUnitsEntry> = proxy
            .call("ListUnits", &())
            .await
            .context("failed to list units")?;

        let kbi_units = units
            .into_iter()
            .filter(|(name, ..)| name.starts_with(&self.unit_prefix) || name.starts_with("kbi-"))
            .map(|(name, _, _, active_state, sub_state, ..)| UnitInfo {
                name,
                active_state,
                sub_state,
            })
            .collect();

        Ok(kbi_units)
    }

    /// Subscribe to systemd Manager signals.
    ///
    /// Must be called before using `events::subscribe_unit_changes` to receive
    /// PropertiesChanged and other unit signals.
    pub async fn subscribe(&self) -> Result<()> {
        let proxy = self.manager_proxy().await?;
        proxy
            .call::<_, _, ()>("Subscribe", &())
            .await
            .context("failed to subscribe to systemd signals")?;
        debug!("subscribed to systemd Manager signals");
        Ok(())
    }

    /// Get the D-Bus object path for a unit by name.
    async fn get_unit_path(&self, unit_name: &str) -> Result<OwnedObjectPath> {
        let proxy = self.manager_proxy().await?;
        let path: OwnedObjectPath = proxy
            .call("GetUnit", &(unit_name,))
            .await
            .with_context(|| format!("failed to get unit path: {unit_name}"))?;
        Ok(path)
    }

    /// Create a proxy for the systemd1 Manager interface.
    async fn manager_proxy(&self) -> Result<zbus::Proxy<'_>> {
        let proxy = zbus::Proxy::new(&self.connection, SYSTEMD_DEST, SYSTEMD_PATH, MANAGER_IFACE)
            .await
            .context("failed to create systemd Manager proxy")?;
        Ok(proxy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_info_construction() {
        let info = UnitInfo {
            name: "kbi-mcp-postgres.service".into(),
            active_state: "active".into(),
            sub_state: "running".into(),
        };
        assert_eq!(info.name, "kbi-mcp-postgres.service");
        assert_eq!(info.active_state, "active");
    }
}
