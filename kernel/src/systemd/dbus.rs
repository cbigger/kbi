//! Read-only unit state over D-Bus, for failure reporting (ADR-0017 d10).
//!
//! The kernel never controls units (ADR-0012 d13): it only reads the state of
//! a server's socket and service, unprivileged, to say why a connection
//! failed. Changing that state is root's job, with `kbi server reset`.

use std::time::Duration;

use tokio::sync::OnceCell;
use zbus::zvariant::OwnedObjectPath;
use zbus::Connection;

const SYSTEMD_DEST: &str = "org.freedesktop.systemd1";
const SYSTEMD_PATH: &str = "/org/freedesktop/systemd1";
const MANAGER_IFACE: &str = "org.freedesktop.systemd1.Manager";
const UNIT_IFACE: &str = "org.freedesktop.systemd1.Unit";
const SOCKET_IFACE: &str = "org.freedesktop.systemd1.Socket";
const SERVICE_IFACE: &str = "org.freedesktop.systemd1.Service";
const PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";

/// How long a diagnosis may take before the failure is reported without it.
pub const QUERY_TIMEOUT: Duration = Duration::from_secs(2);

/// What systemd says about a unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitState {
    /// `loaded`, `not-found`, …
    pub load: String,
    /// `active`, `inactive`, `failed`, …
    pub active: String,
    pub sub: String,
    /// The socket's or service's `Result`: `success`, `start-limit-hit`, …
    pub result: String,
}

/// The system bus, connected once. `None` if it is unavailable.
async fn system_bus() -> Option<&'static Connection> {
    static BUS: OnceCell<Option<Connection>> = OnceCell::const_new();
    BUS.get_or_init(|| async { Connection::system().await.ok() })
        .await
        .as_ref()
}

async fn property(
    conn: &Connection,
    path: &OwnedObjectPath,
    iface: &str,
    name: &str,
) -> Option<String> {
    let proxy = zbus::Proxy::new(conn, SYSTEMD_DEST, path.as_str(), PROPS_IFACE)
        .await
        .ok()?;
    let value: zbus::zvariant::OwnedValue = proxy.call("Get", &(iface, name)).await.ok()?;
    value.try_into().ok()
}

/// The state of `unit`, which must end in `.socket` or `.service`.
/// `LoadUnit` is used rather than `GetUnit`, so a unit that is installed but
/// not loaded reports `loaded`/`inactive`, and a missing one `not-found`.
async fn unit_state(conn: &Connection, unit: &str) -> Option<UnitState> {
    let manager = zbus::Proxy::new(conn, SYSTEMD_DEST, SYSTEMD_PATH, MANAGER_IFACE)
        .await
        .ok()?;
    let path: OwnedObjectPath = manager.call("LoadUnit", &(unit,)).await.ok()?;
    let kind_iface = if unit.ends_with(".socket") {
        SOCKET_IFACE
    } else {
        SERVICE_IFACE
    };
    Some(UnitState {
        load: property(conn, &path, UNIT_IFACE, "LoadState").await?,
        active: property(conn, &path, UNIT_IFACE, "ActiveState").await?,
        sub: property(conn, &path, UNIT_IFACE, "SubState").await?,
        result: property(conn, &path, kind_iface, "Result")
            .await
            .unwrap_or_default(),
    })
}

/// The states of `<base>.socket` and `<base>.service`, within
/// [`QUERY_TIMEOUT`]. `None` if systemd cannot be asked.
pub async fn server_units(base: &str) -> Option<(UnitState, UnitState)> {
    let query = async {
        let bus = system_bus().await?;
        let socket = unit_state(bus, &format!("{base}.socket")).await?;
        let service = unit_state(bus, &format!("{base}.service")).await?;
        Some((socket, service))
    };
    tokio::time::timeout(QUERY_TIMEOUT, query)
        .await
        .ok()
        .flatten()
}

/// Why a server whose units are `<base>.socket` and `<base>.service` could
/// not be reached, from their states. `reset` is the command that clears a
/// failed state. `None` when the units look healthy.
pub fn diagnose(
    base: &str,
    socket: &UnitState,
    service: &UnitState,
    reset: &str,
) -> Option<String> {
    let limit = |r: &str| r.contains("start-limit") || r.contains("trigger-limit");
    if socket.load == "not-found" {
        return Some(format!("{base}.socket is not installed"));
    }
    if socket.active == "failed" || service.active == "failed" {
        let cause = if limit(&socket.result) || limit(&service.result) {
            "start limit reached".to_string()
        } else if service.active == "failed" {
            format!("{base}.service failed ({})", service.result)
        } else {
            format!("{base}.socket failed ({})", socket.result)
        };
        return Some(format!("{cause}; run \"{reset}\""));
    }
    if socket.active != "active" {
        return Some(format!("{base}.socket is not running ({})", socket.active));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(load: &str, active: &str, result: &str) -> UnitState {
        UnitState {
            load: load.into(),
            active: active.into(),
            sub: String::new(),
            result: result.into(),
        }
    }

    const RESET: &str = "kbi server reset postgres";

    #[test]
    fn causes_are_named_with_the_fix() {
        let ok = state("loaded", "active", "success");
        let idle = state("loaded", "inactive", "success");
        let d = |sock: &UnitState, svc: &UnitState| diagnose("kbi-mcp-postgres", sock, svc, RESET);

        assert_eq!(d(&ok, &idle), None, "healthy: socket-activated on demand");
        assert_eq!(
            d(&state("not-found", "inactive", ""), &idle).unwrap(),
            "kbi-mcp-postgres.socket is not installed"
        );
        assert_eq!(
            d(&state("loaded", "failed", "service-start-limit-hit"), &idle).unwrap(),
            "start limit reached; run \"kbi server reset postgres\""
        );
        assert_eq!(
            d(&ok, &state("loaded", "failed", "start-limit-hit")).unwrap(),
            "start limit reached; run \"kbi server reset postgres\""
        );
        assert_eq!(
            d(&ok, &state("loaded", "failed", "exit-code")).unwrap(),
            "kbi-mcp-postgres.service failed (exit-code); run \"kbi server reset postgres\""
        );
        assert_eq!(
            d(&idle, &idle).unwrap(),
            "kbi-mcp-postgres.socket is not running (inactive)"
        );
    }

    /// Reads real unit state from the host's systemd. Run by hand on a host
    /// with systemd: `cargo test -p kbi-kernel -- --ignored reads_real`.
    #[tokio::test]
    #[ignore]
    async fn reads_real_unit_state() {
        let (socket, service) = server_units("dbus").await.expect("systemd answers");
        assert_eq!(socket.load, "loaded");
        assert_eq!(socket.active, "active");
        assert_eq!(service.active, "active");
        let (missing, _) = server_units("kbi-no-such-unit").await.unwrap();
        assert_eq!(missing.load, "not-found");
    }
}
