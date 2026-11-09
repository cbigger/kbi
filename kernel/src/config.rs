//! Kernel configuration, `/etc/kbi/kernel.toml` (architecture.md section 6.1).
//!
//! Handling of problems (ADR-0018 d12, d13):
//! - A file that is not valid TOML is an error: no setting can be trusted.
//! - Unknown sections and keys produce a warning and are ignored.
//! - A known key with a wrong type or an out-of-range value produces a warning
//!   and keeps its default, so a bad hand edit does not take the platform down.
//!
//! Socket paths are fixed by the platform and are not configurable (ADR-0011 d2).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use kbi_names::wire::{self, WireFormat};
use toml::{Table, Value};

/// Default location of the configuration file.
pub const DEFAULT_PATH: &str = "/etc/kbi/kernel.toml";

#[derive(Debug, Clone, PartialEq)]
pub struct KernelConfig {
    pub kernel: KernelSection,
    pub paths: PathsSection,
    pub routing: RoutingSection,
    pub connection: ConnectionSection,
    pub limits: LimitsSection,
    pub permissions: PermissionsSection,
    pub sampling: SamplingSection,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KernelSection {
    pub log_level: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PathsSection {
    pub sampling_profiles: PathBuf,
    /// Read only for the agent-gateway fallback (ADR-0019 d10).
    pub tiers: PathBuf,
    pub listing_cache: PathBuf,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoutingSection {
    /// Separator and wire-name budget, validated together (ADR-0004 d6, ADR-0013 d8).
    pub wire: WireFormat,
    pub resource_scheme: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConnectionSection {
    pub connect_timeout_secs: u64,
    pub idle_timeout_secs: u64,
    pub reconnect_backoff_initial_ms: u64,
    pub reconnect_backoff_max_ms: u64,
    pub max_sessions_per_server: u32,
    pub max_sessions_per_server_ring2: u32,
    pub serialized_queue_timeout_secs: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LimitsSection {
    pub max_message_bytes: u64,
    pub writer_queue_messages: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PermissionsSection {
    pub policy_cache_ttl_secs: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SamplingSection {
    pub fallback_enabled: bool,
    pub default_budget_per_agent: u64,
    pub default_budget_per_server: u64,
}

impl Default for KernelConfig {
    fn default() -> Self {
        KernelConfig {
            kernel: KernelSection {
                log_level: "info".into(),
            },
            paths: PathsSection {
                sampling_profiles: "/etc/kbi/sampling".into(),
                tiers: "/etc/kbi/tiers.yaml".into(),
                listing_cache: "/var/lib/kbi/kernel/listings".into(),
            },
            routing: RoutingSection {
                wire: WireFormat::default(),
                resource_scheme: kbi_names::uri::DEFAULT_SCHEME.into(),
            },
            connection: ConnectionSection {
                connect_timeout_secs: 10,
                idle_timeout_secs: 300,
                reconnect_backoff_initial_ms: 1000,
                reconnect_backoff_max_ms: 30_000,
                max_sessions_per_server: 4,
                max_sessions_per_server_ring2: 2,
                serialized_queue_timeout_secs: 60,
            },
            limits: LimitsSection {
                max_message_bytes: 16 * 1024 * 1024,
                writer_queue_messages: 1024,
            },
            permissions: PermissionsSection {
                policy_cache_ttl_secs: 300,
            },
            sampling: SamplingSection {
                fallback_enabled: true,
                default_budget_per_agent: 100_000,
                default_budget_per_server: 50_000,
            },
        }
    }
}

/// Every section and key the kernel understands.
const SCHEMA: &[(&str, &[&str])] = &[
    ("kernel", &["log_level"]),
    ("paths", &["sampling_profiles", "tiers", "listing_cache"]),
    (
        "routing",
        &["namespace_separator", "resource_scheme", "max_wire_name"],
    ),
    (
        "connection",
        &[
            "connect_timeout_secs",
            "idle_timeout_secs",
            "reconnect_backoff_initial_ms",
            "reconnect_backoff_max_ms",
            "max_sessions_per_server",
            "max_sessions_per_server_ring2",
            "serialized_queue_timeout_secs",
        ],
    ),
    ("limits", &["max_message_bytes", "writer_queue_messages"]),
    ("permissions", &["policy_cache_ttl_secs"]),
    (
        "sampling",
        &[
            "fallback_enabled",
            "default_budget_per_agent",
            "default_budget_per_server",
        ],
    ),
];

const LOG_LEVELS: &[&str] = &["trace", "debug", "info", "warn", "error"];

/// Smallest accepted `max_message_bytes`; anything smaller cannot carry an
/// ordinary `initialize` exchange.
const MIN_MESSAGE_BYTES: u64 = 4096;

/// Reads typed values out of the TOML table, recording a warning and keeping
/// the default for anything missing-but-wrong.
struct Reader<'a> {
    root: &'a Table,
    warnings: Vec<String>,
}

impl<'a> Reader<'a> {
    fn value(&self, section: &str, key: &str) -> Option<&'a Value> {
        self.root.get(section)?.as_table()?.get(key)
    }

    fn warn(&mut self, section: &str, key: &str, msg: impl std::fmt::Display) {
        self.warnings
            .push(format!("[{section}] {key}: {msg}; using the default"));
    }

    fn string(&mut self, section: &str, key: &str, target: &mut String) {
        match self.value(section, key) {
            None => {}
            Some(Value::String(s)) => *target = s.clone(),
            Some(other) => self.warn(
                section,
                key,
                format!("expected a string, got {}", other.type_str()),
            ),
        }
    }

    fn u64_min(&mut self, section: &str, key: &str, min: u64, target: &mut u64) {
        match self.value(section, key) {
            None => {}
            Some(Value::Integer(n)) if *n >= 0 && (*n as u64) >= min => *target = *n as u64,
            Some(Value::Integer(n)) => {
                self.warn(section, key, format!("{n} is below the minimum {min}"))
            }
            Some(other) => self.warn(
                section,
                key,
                format!("expected an integer, got {}", other.type_str()),
            ),
        }
    }

    fn u32_min(&mut self, section: &str, key: &str, min: u32, target: &mut u32) {
        let mut v = u64::from(*target);
        self.u64_min(section, key, u64::from(min), &mut v);
        match u32::try_from(v) {
            Ok(n) => *target = n,
            Err(_) => self.warn(section, key, format!("{v} is too large")),
        }
    }

    fn bool(&mut self, section: &str, key: &str, target: &mut bool) {
        match self.value(section, key) {
            None => {}
            Some(Value::Boolean(b)) => *target = *b,
            Some(other) => self.warn(
                section,
                key,
                format!("expected true or false, got {}", other.type_str()),
            ),
        }
    }

    fn abs_path(&mut self, section: &str, key: &str, target: &mut PathBuf) {
        let mut s = target.to_string_lossy().into_owned();
        self.string(section, key, &mut s);
        if Path::new(&s).is_absolute() {
            *target = PathBuf::from(s);
        } else {
            self.warn(section, key, format!("{s:?} is not an absolute path"));
        }
    }
}

impl KernelConfig {
    /// Parse configuration text. Returns the configuration and any warnings.
    /// Fails only if the text is not valid TOML.
    pub fn parse(text: &str) -> Result<(KernelConfig, Vec<String>)> {
        let root: Table = text.parse().context("kernel.toml is not valid TOML")?;
        let mut r = Reader {
            root: &root,
            warnings: Vec::new(),
        };

        // Unknown sections and keys (ADR-0018 d13).
        for (section, value) in &root {
            match SCHEMA.iter().find(|(s, _)| s == section) {
                None => r
                    .warnings
                    .push(format!("unknown section [{section}] ignored")),
                Some((_, keys)) => match value.as_table() {
                    None => r
                        .warnings
                        .push(format!("[{section}] is not a table; section ignored")),
                    Some(table) => {
                        for key in table.keys() {
                            if !keys.contains(&key.as_str()) {
                                r.warnings
                                    .push(format!("unknown key [{section}] {key} ignored"));
                            }
                        }
                    }
                },
            }
        }

        let mut c = KernelConfig::default();

        let mut level = c.kernel.log_level.clone();
        r.string("kernel", "log_level", &mut level);
        if LOG_LEVELS.contains(&level.as_str()) {
            c.kernel.log_level = level;
        } else {
            r.warn(
                "kernel",
                "log_level",
                format!("{level:?} is not one of {LOG_LEVELS:?}"),
            );
        }

        r.abs_path("paths", "sampling_profiles", &mut c.paths.sampling_profiles);
        r.abs_path("paths", "tiers", &mut c.paths.tiers);
        r.abs_path("paths", "listing_cache", &mut c.paths.listing_cache);

        // Separator first, then the budget checked against it.
        let mut separator = wire::SEPARATOR.to_string();
        r.string("routing", "namespace_separator", &mut separator);
        if let Err(e) = wire::validate_separator(&separator) {
            r.warn("routing", "namespace_separator", e);
            separator = wire::SEPARATOR.to_string();
        }
        let mut max = wire::DEFAULT_MAX_WIRE_NAME as u64;
        r.u64_min("routing", "max_wire_name", 0, &mut max);
        c.routing.wire = match WireFormat::new(separator.clone(), max as usize) {
            Ok(f) => f,
            Err(e) => {
                r.warn("routing", "max_wire_name", e);
                let budget = wire::DEFAULT_MAX_WIRE_NAME.max(wire::min_wire_name(&separator));
                WireFormat::new(separator, budget)
                    .expect("default budget fits a validated separator")
            }
        };
        let mut scheme = c.routing.resource_scheme.clone();
        r.string("routing", "resource_scheme", &mut scheme);
        match kbi_names::uri::validate_scheme(&scheme) {
            Ok(()) => c.routing.resource_scheme = scheme,
            Err(e) => r.warn("routing", "resource_scheme", e),
        }

        let conn = &mut c.connection;
        r.u64_min(
            "connection",
            "connect_timeout_secs",
            1,
            &mut conn.connect_timeout_secs,
        );
        r.u64_min(
            "connection",
            "idle_timeout_secs",
            1,
            &mut conn.idle_timeout_secs,
        );
        let (mut initial, mut maximum) = (
            conn.reconnect_backoff_initial_ms,
            conn.reconnect_backoff_max_ms,
        );
        r.u64_min(
            "connection",
            "reconnect_backoff_initial_ms",
            1,
            &mut initial,
        );
        r.u64_min("connection", "reconnect_backoff_max_ms", 1, &mut maximum);
        if initial <= maximum {
            conn.reconnect_backoff_initial_ms = initial;
            conn.reconnect_backoff_max_ms = maximum;
        } else {
            r.warn(
                "connection",
                "reconnect_backoff_initial_ms",
                format!("{initial} exceeds reconnect_backoff_max_ms {maximum}"),
            );
        }
        r.u32_min(
            "connection",
            "max_sessions_per_server",
            1,
            &mut conn.max_sessions_per_server,
        );
        r.u32_min(
            "connection",
            "max_sessions_per_server_ring2",
            1,
            &mut conn.max_sessions_per_server_ring2,
        );
        r.u64_min(
            "connection",
            "serialized_queue_timeout_secs",
            1,
            &mut conn.serialized_queue_timeout_secs,
        );

        r.u64_min(
            "limits",
            "max_message_bytes",
            MIN_MESSAGE_BYTES,
            &mut c.limits.max_message_bytes,
        );
        r.u64_min(
            "limits",
            "writer_queue_messages",
            1,
            &mut c.limits.writer_queue_messages,
        );

        r.u64_min(
            "permissions",
            "policy_cache_ttl_secs",
            1,
            &mut c.permissions.policy_cache_ttl_secs,
        );

        r.bool(
            "sampling",
            "fallback_enabled",
            &mut c.sampling.fallback_enabled,
        );
        r.u64_min(
            "sampling",
            "default_budget_per_agent",
            0,
            &mut c.sampling.default_budget_per_agent,
        );
        r.u64_min(
            "sampling",
            "default_budget_per_server",
            0,
            &mut c.sampling.default_budget_per_server,
        );

        Ok((c, r.warnings))
    }

    /// Load from a file. A missing file yields the defaults.
    pub fn load(path: &Path) -> Result<(KernelConfig, Vec<String>)> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).with_context(|| format!("in {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Ok((KernelConfig::default(), Vec::new()))
            }
            Err(e) => Err(e).with_context(|| format!("failed to read {}", path.display())),
        }
    }

    /// The separator between server and tool names on the wire.
    pub fn separator(&self) -> &str {
        self.routing.wire.separator()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> (KernelConfig, Vec<String>) {
        KernelConfig::parse(text).unwrap()
    }

    #[test]
    fn shipped_config_parses_cleanly() {
        let (c, warnings) = parse(include_str!("../../config/kernel.toml"));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(c, KernelConfig::default());
    }

    #[test]
    fn empty_file_gives_defaults() {
        let (c, warnings) = parse("");
        assert!(warnings.is_empty());
        assert_eq!(c, KernelConfig::default());
        assert_eq!(c.separator(), "__");
        assert_eq!(c.routing.wire.max(), 64);
    }

    #[test]
    fn values_are_read() {
        let (c, warnings) = parse(
            r#"
[kernel]
log_level = "debug"
[paths]
tiers = "/srv/kbi/tiers.yaml"
[routing]
namespace_separator = "___"
max_wire_name = 128
resource_scheme = "kbi2"
[connection]
max_sessions_per_server = 8
[limits]
writer_queue_messages = 16
[sampling]
fallback_enabled = false
"#,
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(c.kernel.log_level, "debug");
        assert_eq!(c.paths.tiers, PathBuf::from("/srv/kbi/tiers.yaml"));
        assert_eq!(c.separator(), "___");
        assert_eq!(c.routing.wire.max(), 128);
        assert_eq!(c.routing.resource_scheme, "kbi2");
        assert_eq!(c.connection.max_sessions_per_server, 8);
        assert_eq!(c.limits.writer_queue_messages, 16);
        assert!(!c.sampling.fallback_enabled);
    }

    #[test]
    fn unknown_sections_and_keys_warn() {
        // Keys removed by ADR-0018 d12, and the Revision 2 tables.
        let (c, warnings) = parse(
            r#"
[kernel]
log_level = "info"
pid_file = "/run/kbi/kernel.pid"
[routing]
tool_collision = "reject"
[security]
request_timeout_secs = 300
[tasks]
enabled = true
"#,
        );
        assert_eq!(c, KernelConfig::default());
        let all = warnings.join("\n");
        for needle in [
            "[kernel] pid_file",
            "[routing] tool_collision",
            "[security]",
            "[tasks]",
        ] {
            assert!(all.contains(needle), "missing warning for {needle}: {all}");
        }
        assert_eq!(warnings.len(), 4);
    }

    #[test]
    fn bad_values_warn_and_keep_defaults() {
        let (c, warnings) = parse(
            r#"
[kernel]
log_level = "loud"
[paths]
tiers = "relative/tiers.yaml"
[routing]
namespace_separator = "/"
max_wire_name = 32
resource_scheme = "KBI"
[connection]
connect_timeout_secs = 0
max_sessions_per_server = "four"
reconnect_backoff_initial_ms = 5000
reconnect_backoff_max_ms = 100
[limits]
max_message_bytes = 10
[sampling]
fallback_enabled = "yes"
"#,
        );
        assert_eq!(c, KernelConfig::default());
        assert_eq!(warnings.len(), 10, "{warnings:#?}");
        assert!(warnings.iter().all(|w| w.ends_with("using the default")));
    }

    #[test]
    fn budget_is_checked_against_the_separator() {
        let (c, w) = parse("[routing]\nnamespace_separator = \"___\"\nmax_wire_name = 34\n");
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!(c.separator(), "___");
        assert_eq!(c.routing.wire.max(), 64);
        let (c, w) = parse("[routing]\nmax_wire_name = 34\n");
        assert!(w.is_empty());
        assert_eq!(c.routing.wire.max(), 34);
    }

    #[test]
    fn section_that_is_not_a_table() {
        let (c, w) = parse("limits = 5\n");
        assert_eq!(c, KernelConfig::default());
        assert_eq!(
            w,
            vec!["[limits] is not a table; section ignored".to_string()]
        );
    }

    #[test]
    fn invalid_toml_is_an_error() {
        assert!(KernelConfig::parse("[kernel\nlog_level = ").is_err());
    }

    #[test]
    fn missing_file_gives_defaults() {
        let (c, w) = KernelConfig::load(Path::new("/nonexistent/kbi/kernel.toml")).unwrap();
        assert_eq!(c, KernelConfig::default());
        assert!(w.is_empty());
    }
}
