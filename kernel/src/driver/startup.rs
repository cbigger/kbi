//! State the driver loads before routing: the catalog of servers and the tier
//! configuration.

use std::path::Path;

use kbi_tiers::TierConfig;
use tracing::{error, info, warn};

use crate::router::types::{Catalog, CatalogEntry};

/// The shipped tiers.yaml, used when the file is missing or unreadable.
const DEFAULT_TIERS: &str = include_str!("../../../config/tiers.yaml");

/// The shipped servers. Installed packages join the catalog when kbi-apply's
/// notifications are wired up (Phase 3).
pub fn shipped_catalog() -> Catalog {
    let summary = |name: &str| match name {
        "core-fs" => "Files and commands in your own account.",
        "policy" => "Server policies: what each package may do.",
        "registry" => "The package catalog and each package's usage guide.",
        "sampling" => "Fallback sampling and the token ledger.",
        "agent-gw" => "Agent profiles and KBI instructions.",
        _ => "",
    };
    Catalog {
        servers: kbi_names::SHIPPED_SERVER_NAMES
            .iter()
            .map(|name| {
                let entry = CatalogEntry {
                    summary: Some(summary(name).to_string()).filter(|s| !s.is_empty()),
                    skill_uri: None,
                    ring: 0,
                    max_sessions: None,
                };
                (name.to_string(), entry)
            })
            .collect(),
    }
}

fn default_tiers() -> TierConfig {
    TierConfig::parse(DEFAULT_TIERS)
        .expect("the shipped tiers.yaml parses")
        .0
}

/// Load tiers.yaml. A missing file or one that is not YAML falls back to the
/// shipped default; warnings are logged (ADR-0018 d13).
pub fn load_tiers(path: &Path) -> TierConfig {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) => {
            info!(path = %path.display(), error = %e, "tiers.yaml not readable; using the shipped default");
            return default_tiers();
        }
    };
    match TierConfig::parse(&text) {
        Ok((tiers, warnings)) => {
            for w in warnings {
                warn!(path = %path.display(), "tiers.yaml: {w}");
            }
            tiers
        }
        Err(e) => {
            error!(path = %path.display(), error = %e, "tiers.yaml is invalid; using the shipped default");
            default_tiers()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_the_shipped_servers() {
        let c = shipped_catalog();
        assert_eq!(c.servers.len(), kbi_names::SHIPPED_SERVER_NAMES.len());
        assert!(c.servers["core-fs"].summary.is_some());
    }

    #[test]
    fn tiers_fall_back_to_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let missing = load_tiers(&dir.path().join("none.yaml"));
        assert!(missing.is_tier1("core-fs", "read_file", None));
        let bad = dir.path().join("bad.yaml");
        std::fs::write(&bad, "tier1: [").unwrap();
        assert_eq!(load_tiers(&bad), missing);
        let good = dir.path().join("good.yaml");
        std::fs::write(&good, "tier1: []\n").unwrap();
        assert!(!load_tiers(&good).is_tier1("core-fs", "read_file", None));
    }
}
