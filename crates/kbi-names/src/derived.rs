//! Names and paths derived from server names and usernames.
//!
//! Socket layout: ADR-0011 d1. Accounts and per-agent units: ADR-0020.
//! Callers validate inputs with [`crate::validate_server_name`] and
//! [`crate::validate_username`] first; these functions only format.

use std::path::PathBuf;

pub const RUN_DIR: &str = "/run/kbi";
pub const KERNEL_SOCKET: &str = "/run/kbi/kernel.sock";
pub const KERNEL_CONTROL_SOCKET: &str = "/run/kbi/kernel-control.sock";
pub const APPLY_UNITS_SOCKET: &str = "/run/kbi/apply-units.sock";
pub const APPLY_ADMIN_SOCKET: &str = "/run/kbi/apply-admin.sock";

/// `kbi-server-<name>`: the permission-marker group for a server.
pub fn server_group(server: &str) -> String {
    format!("kbi-server-{server}")
}

/// `kbi-mcp-<name>`: the service account of a shared installed server.
pub fn server_account(server: &str) -> String {
    format!("kbi-mcp-{server}")
}

/// `kbi-mcp-<name>`: the unit base name of an installed server.
pub fn installed_unit(server: &str) -> String {
    format!("kbi-mcp-{server}")
}

/// `kbi-mcp-<name>@<user>`: the unit instance of a per-agent installed server.
pub fn per_agent_unit_instance(server: &str, user: &str) -> String {
    format!("kbi-mcp-{server}@{user}")
}

/// `kbi-core-fs@<user>`: an agent's core-fs instance.
pub fn core_fs_unit_instance(user: &str) -> String {
    format!("kbi-core-fs@{user}")
}

/// `kbi-<name>`: the unit base name of a shipped system server.
pub fn system_unit(server: &str) -> String {
    format!("kbi-{server}")
}

/// The unit base name (without `.socket` or `.service`) that runs `server`,
/// for `user`'s instance where the server is per agent. `None` for core-fs
/// without a user, because every agent has its own.
pub fn server_unit(server: &str, user: Option<&str>) -> Option<String> {
    match (server, user) {
        ("core-fs", Some(user)) => Some(core_fs_unit_instance(user)),
        ("core-fs", None) => None,
        (s, _) if crate::is_shipped_server_name(s) => Some(system_unit(s)),
        (s, Some(user)) => Some(per_agent_unit_instance(s, user)),
        (s, None) => Some(installed_unit(s)),
    }
}

/// Socket of a system server: `/run/kbi/system/<name>.sock`.
pub fn system_server_socket(server: &str) -> PathBuf {
    PathBuf::from(format!("{RUN_DIR}/system/{server}.sock"))
}

/// Socket of a shared installed server: `/run/kbi/servers/<name>.sock`.
pub fn installed_server_socket(server: &str) -> PathBuf {
    PathBuf::from(format!("{RUN_DIR}/servers/{server}.sock"))
}

/// Per-agent socket directory: `/run/kbi/agents/<user>/`.
pub fn agent_socket_dir(user: &str) -> PathBuf {
    PathBuf::from(format!("{RUN_DIR}/agents/{user}"))
}

/// An agent's core-fs socket: `/run/kbi/agents/<user>/core-fs.sock`.
pub fn core_fs_socket(user: &str) -> PathBuf {
    agent_socket_dir(user).join("core-fs.sock")
}

/// A per-agent installed server's socket: `/run/kbi/agents/<user>/<name>.sock`.
pub fn per_agent_server_socket(server: &str, user: &str) -> PathBuf {
    agent_socket_dir(user).join(format!("{server}.sock"))
}

/// A server's egress proxy socket: `/run/kbi/egress/servers/<name>.sock`.
pub fn server_egress_socket(server: &str) -> PathBuf {
    PathBuf::from(format!("{RUN_DIR}/egress/servers/{server}.sock"))
}

/// An agent's egress proxy socket: `/run/kbi/egress/agents/<user>.sock`.
pub fn agent_egress_socket(user: &str) -> PathBuf {
    PathBuf::from(format!("{RUN_DIR}/egress/agents/{user}.sock"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_names() {
        assert_eq!(server_group("postgres"), "kbi-server-postgres");
        assert_eq!(server_account("postgres"), "kbi-mcp-postgres");
        assert_eq!(
            per_agent_unit_instance("notes", "alice"),
            "kbi-mcp-notes@alice"
        );
        assert_eq!(core_fs_unit_instance("root"), "kbi-core-fs@root");
        // Longest server name still fits a 31-character account name.
        assert!(server_account(&"a".repeat(crate::SERVER_NAME_MAX)).len() <= 31);
        assert!(server_group(&"a".repeat(crate::SERVER_NAME_MAX)).len() <= 31);
    }

    #[test]
    fn socket_paths_are_separated_by_kind() {
        assert_eq!(
            system_server_socket("policy"),
            PathBuf::from("/run/kbi/system/policy.sock")
        );
        assert_eq!(
            installed_server_socket("policy"),
            PathBuf::from("/run/kbi/servers/policy.sock")
        );
        assert_eq!(
            core_fs_socket("alice"),
            PathBuf::from("/run/kbi/agents/alice/core-fs.sock")
        );
        // The collision from audit finding A5 cannot occur: an installed server
        // named core-fs-alice lives in a different directory from alice's core-fs.
        assert_ne!(
            installed_server_socket("core-fs-alice"),
            core_fs_socket("alice")
        );
        assert_eq!(
            per_agent_server_socket("notes", "alice"),
            PathBuf::from("/run/kbi/agents/alice/notes.sock")
        );
        assert_eq!(
            server_egress_socket("github"),
            PathBuf::from("/run/kbi/egress/servers/github.sock")
        );
        assert_eq!(
            agent_egress_socket("claude"),
            PathBuf::from("/run/kbi/egress/agents/claude.sock")
        );
    }

    #[test]
    fn unit_names_follow_the_server_kind() {
        assert_eq!(
            server_unit("core-fs", Some("alice")).as_deref(),
            Some("kbi-core-fs@alice")
        );
        assert_eq!(server_unit("core-fs", None), None);
        assert_eq!(
            server_unit("agent-gw", None).as_deref(),
            Some("kbi-agent-gw")
        );
        assert_eq!(
            server_unit("policy", Some("alice")).as_deref(),
            Some("kbi-policy")
        );
        assert_eq!(
            server_unit("postgres", None).as_deref(),
            Some("kbi-mcp-postgres")
        );
        assert_eq!(
            server_unit("notes", Some("alice")).as_deref(),
            Some("kbi-mcp-notes@alice")
        );
    }
}
