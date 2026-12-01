//! Where things are on the host. The installed layout is fixed; tests point
//! it at temporary directories (Phase 4 plan, design decision 8).

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// Generated units: `/etc/systemd/system`.
    pub units_dir: PathBuf,
    /// Generated configuration: `/etc/kbi/generated`.
    pub generated_dir: PathBuf,
    /// Sampling profiles: `/etc/kbi/sampling`.
    pub sampling_dir: PathBuf,
    /// Root's per-server configuration: `/etc/kbi/config`.
    pub config_dir: PathBuf,
    /// Root's per-server credentials: `/etc/kbi/credentials`.
    pub credentials_dir: PathBuf,
    /// Root's approval records: `/etc/kbi/approvals`.
    pub approvals_dir: PathBuf,
    /// Installed packages: `/var/lib/kbi/packages`.
    pub packages_dir: PathBuf,
    /// Staged packages: `/var/lib/kbi/quarantine` (ADR-0043 d10).
    pub quarantine_dir: PathBuf,
    /// The group that may read profiles and the catalog: `kbi-kernel`.
    pub kernel_gid: Option<u32>,
}

impl Layout {
    pub fn installed() -> Self {
        Layout {
            units_dir: "/etc/systemd/system".into(),
            generated_dir: "/etc/kbi/generated".into(),
            sampling_dir: "/etc/kbi/sampling".into(),
            config_dir: "/etc/kbi/config".into(),
            credentials_dir: "/etc/kbi/credentials".into(),
            approvals_dir: "/etc/kbi/approvals".into(),
            packages_dir: "/var/lib/kbi/packages".into(),
            quarantine_dir: "/var/lib/kbi/quarantine".into(),
            kernel_gid: crate::peer::group_gid("kbi-kernel"),
        }
    }

    /// The same layout under `root`, for tests.
    pub fn under(root: &Path) -> Self {
        Layout {
            units_dir: root.join("units"),
            generated_dir: root.join("generated"),
            sampling_dir: root.join("sampling"),
            config_dir: root.join("config"),
            credentials_dir: root.join("credentials"),
            approvals_dir: root.join("approvals"),
            packages_dir: root.join("packages"),
            quarantine_dir: root.join("quarantine"),
            kernel_gid: None,
        }
    }

    /// The directories generated files may be written under.
    pub fn output_roots(&self) -> Vec<PathBuf> {
        vec![
            self.units_dir.clone(),
            self.generated_dir.clone(),
            self.sampling_dir.clone(),
        ]
    }

    /// An installed package's directory, named by the digest's hex part
    /// alone: a `:` in the name would be read as the separator in systemd's
    /// bind directives.
    pub fn package_dir(&self, server: &str, digest: &str) -> PathBuf {
        let hex = digest.strip_prefix("sha256:").unwrap_or(digest);
        self.packages_dir.join(server).join(hex)
    }
}
