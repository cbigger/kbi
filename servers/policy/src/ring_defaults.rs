use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

/// Ring-level default sandbox parameters loaded from YAML config.
#[derive(Debug, Clone, Deserialize)]
pub struct RingDefaults {
    #[serde(default)]
    pub protect_system: String,
    #[serde(default)]
    pub memory_max: String,
    #[serde(default)]
    pub memory_high: String,
    #[serde(default)]
    pub cpu_quota: String,
    #[serde(default)]
    pub tasks_max: String,
    #[serde(default)]
    pub syscall_filter: String,
    #[serde(default)]
    pub syscall_deny: Vec<String>,
    #[serde(default)]
    pub default_capabilities: Vec<String>,
    #[serde(default)]
    pub restart_sec: Option<u32>,
}

/// Load ring defaults from the config directory.
pub fn load(ring: u8, defaults_dir: &str) -> Result<RingDefaults> {
    let filename = format!("ring{ring}.yaml");
    let path = Path::new(defaults_dir).join(&filename);
    let contents = std::fs::read_to_string(&path)
        .with_context(|| format!("failed to read ring defaults from {}", path.display()))?;
    let defaults: RingDefaults = serde_yaml::from_str(&contents)
        .with_context(|| format!("failed to parse {}", path.display()))?;
    Ok(defaults)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ring_defaults() {
        let yaml = r#"
protect_system: "strict"
memory_max: "1G"
cpu_quota: "50%"
tasks_max: "64"
syscall_filter: "@system-service"
syscall_deny:
  - "@mount"
  - "@reboot"
default_capabilities:
  - CAP_NET_BIND_SERVICE
restart_sec: 3
"#;
        let defaults: RingDefaults = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(defaults.memory_max, "1G");
        assert_eq!(defaults.syscall_deny.len(), 2);
        assert_eq!(defaults.default_capabilities.len(), 1);
    }
}
