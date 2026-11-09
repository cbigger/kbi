//! What an agent may use, from its account (ADR-0009 d9, d10; ADR-0018 d16).
//!
//! - `kbi-server-<name>` grants server `<name>`;
//! - `kbi-exec` grants core-fs `write_file` and `execute_command`;
//! - root, and the kernel's own UID, have full access.
//!
//! Group membership is read through NSS at connect. Revocation and
//! re-resolution on change arrive with the control socket in Phase 3.

pub mod peercred;

use crate::router::types::Permissions;

pub const EXEC_GROUP: &str = "kbi-exec";

/// Permissions from an account's group names (pure; the lookups are done by
/// the caller).
pub fn from_groups(
    uid: u32,
    kernel_uid: u32,
    username: Option<String>,
    groups: &[String],
) -> Permissions {
    let prefix = kbi_names::derived::server_group("");
    Permissions {
        username,
        servers: groups
            .iter()
            .filter_map(|g| g.strip_prefix(prefix.as_str()))
            .filter(|s| kbi_names::validate_server_name(s).is_ok())
            .map(str::to_string)
            .collect(),
        exec: groups.iter().any(|g| g == EXEC_GROUP),
        full_access: uid == 0 || uid == kernel_uid,
    }
}

/// Resolve the permissions of `uid`. This blocks on NSS, so it runs off the
/// router. A UID without a passwd entry has no username and no groups; a
/// failed group lookup is an error, so nothing is granted by accident.
pub fn resolve(uid: u32, kernel_uid: u32) -> Result<Permissions, String> {
    let Some((username, gid)) = peercred::lookup_user(uid) else {
        return Ok(from_groups(uid, kernel_uid, None, &[]));
    };
    let groups = peercred::group_names(&username, gid)
        .ok_or_else(|| format!("group lookup failed for {username}"))?;
    Ok(from_groups(uid, kernel_uid, Some(username), &groups))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn server_groups_and_exec() {
        let p = from_groups(
            1000,
            999,
            Some("alice".into()),
            &names(&[
                "alice",
                "kbi-agents",
                "kbi-server-postgres",
                "kbi-exec",
                "kbi-server-Bad_Name",
            ]),
        );
        assert_eq!(p.servers.iter().collect::<Vec<_>>(), vec!["postgres"]);
        assert!(p.exec);
        assert!(!p.full_access);
        assert_eq!(p.username.as_deref(), Some("alice"));
    }

    #[test]
    fn root_and_the_kernels_own_uid_have_full_access() {
        assert!(from_groups(0, 999, Some("root".into()), &[]).full_access);
        assert!(from_groups(999, 999, None, &[]).full_access);
        assert!(!from_groups(1000, 999, None, &[]).full_access);
    }

    #[test]
    fn resolves_the_current_user() {
        let uid = unsafe { libc::getuid() };
        let p = resolve(uid, uid).unwrap();
        assert!(p.username.is_some());
        assert!(p.full_access, "the kernel's own UID");
    }
}
