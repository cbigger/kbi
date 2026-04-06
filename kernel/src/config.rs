use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

/// Top-level kernel configuration, loaded from `/etc/kbi/kernel.toml`.
#[derive(Debug, Clone, Deserialize)]
pub struct KernelConfig {
    pub kernel: KernelSection,
    #[serde(default)]
    pub boot: BootSection,
    #[serde(default)]
    pub routing: RoutingSection,
    #[serde(default)]
    pub sampling: SamplingSection,
    #[serde(default)]
    pub security: SecuritySection,
    #[serde(default)]
    pub tasks: TasksSection,
    #[serde(default)]
    pub systemd: SystemdSection,
}

#[derive(Debug, Clone, Deserialize)]
pub struct KernelSection {
    #[serde(default = "default_agent_socket")]
    pub agent_socket: String,
    #[serde(default = "default_server_socket_dir")]
    pub server_socket_dir: String,
    #[serde(default = "default_pid_file")]
    pub pid_file: String,
    #[serde(default = "default_log_level")]
    pub log_level: String,
}

impl Default for KernelSection {
    fn default() -> Self {
        Self {
            agent_socket: default_agent_socket(),
            server_socket_dir: default_server_socket_dir(),
            pid_file: default_pid_file(),
            log_level: default_log_level(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct BootSection {
    #[serde(default = "default_boot_servers")]
    pub servers: Vec<String>,
}

impl Default for BootSection {
    fn default() -> Self {
        Self {
            servers: default_boot_servers(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct RoutingSection {
    #[serde(default = "default_namespace_separator")]
    pub namespace_separator: String,
    #[serde(default = "default_tool_collision")]
    pub tool_collision: String,
}

impl Default for RoutingSection {
    fn default() -> Self {
        Self {
            namespace_separator: default_namespace_separator(),
            tool_collision: default_tool_collision(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct SamplingSection {
    #[serde(default = "default_true")]
    pub fallback_enabled: bool,
    #[serde(default = "default_agent_budget")]
    pub default_budget_per_agent: u64,
    #[serde(default = "default_server_budget")]
    pub default_budget_per_server: u64,
}

impl Default for SamplingSection {
    fn default() -> Self {
        Self {
            fallback_enabled: true,
            default_budget_per_agent: default_agent_budget(),
            default_budget_per_server: default_server_budget(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct SecuritySection {
    #[serde(default = "default_cache_ttl")]
    pub policy_cache_ttl_secs: u64,
    #[serde(default = "default_max_chain_depth")]
    pub max_call_chain_depth: u32,
    #[serde(default = "default_request_timeout")]
    pub request_timeout_secs: u64,
    #[serde(default = "default_sampling_timeout")]
    pub sampling_timeout_secs: u64,
}

impl Default for SecuritySection {
    fn default() -> Self {
        Self {
            policy_cache_ttl_secs: default_cache_ttl(),
            max_call_chain_depth: default_max_chain_depth(),
            request_timeout_secs: default_request_timeout(),
            sampling_timeout_secs: default_sampling_timeout(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct TasksSection {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_max_tasks_agent")]
    pub max_active_per_agent: u32,
    #[serde(default = "default_max_tasks_server")]
    pub max_active_per_server: u32,
    #[serde(default = "default_task_timeout")]
    pub default_timeout_secs: u64,
}

impl Default for TasksSection {
    fn default() -> Self {
        Self {
            enabled: true,
            max_active_per_agent: default_max_tasks_agent(),
            max_active_per_server: default_max_tasks_server(),
            default_timeout_secs: default_task_timeout(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct SystemdSection {
    #[serde(default = "default_dbus_address")]
    pub dbus_address: String,
    #[serde(default = "default_unit_prefix")]
    pub unit_prefix: String,
    #[serde(default = "default_unit_directory")]
    pub unit_directory: String,
}

impl Default for SystemdSection {
    fn default() -> Self {
        Self {
            dbus_address: default_dbus_address(),
            unit_prefix: default_unit_prefix(),
            unit_directory: default_unit_directory(),
        }
    }
}

fn default_agent_socket() -> String {
    "/run/kbi/kernel.sock".into()
}
fn default_server_socket_dir() -> String {
    "/run/kbi/servers".into()
}
fn default_pid_file() -> String {
    "/run/kbi/kernel.pid".into()
}
fn default_log_level() -> String {
    "info".into()
}
fn default_boot_servers() -> Vec<String> {
    vec![
        "policy".into(),
        "registry".into(),
        "sampling".into(),
        "agent-gateway".into(),
        "core-fs".into(),
    ]
}
fn default_namespace_separator() -> String {
    "/".into()
}
fn default_tool_collision() -> String {
    "reject".into()
}
fn default_true() -> bool {
    true
}
fn default_agent_budget() -> u64 {
    100_000
}
fn default_server_budget() -> u64 {
    50_000
}
fn default_cache_ttl() -> u64 {
    300
}
fn default_max_chain_depth() -> u32 {
    5
}
fn default_request_timeout() -> u64 {
    300
}
fn default_sampling_timeout() -> u64 {
    60
}
fn default_max_tasks_agent() -> u32 {
    20
}
fn default_max_tasks_server() -> u32 {
    50
}
fn default_task_timeout() -> u64 {
    3600
}
fn default_dbus_address() -> String {
    "unix:path=/run/dbus/system_bus_socket".into()
}
fn default_unit_prefix() -> String {
    "kbi-mcp-".into()
}
fn default_unit_directory() -> String {
    "/etc/systemd/system".into()
}

impl KernelConfig {
    /// Load configuration from a TOML file.
    pub fn load(path: &Path) -> Result<Self> {
        let contents = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read config file: {}", path.display()))?;
        let config: KernelConfig =
            toml::from_str(&contents).with_context(|| "failed to parse kernel.toml")?;
        Ok(config)
    }

    /// Load from the default path, or return defaults if the file doesn't exist.
    pub fn load_or_default() -> Result<Self> {
        let path = Path::new("/etc/kbi/kernel.toml");
        if path.exists() {
            Self::load(path)
        } else {
            Ok(toml::from_str("[kernel]")?)
        }
    }

    /// Return the socket path for a named server.
    pub fn server_socket_path(&self, server_name: &str) -> String {
        format!("{}/{}.sock", self.kernel.server_socket_dir, server_name)
    }
}
