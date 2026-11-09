//! Sampling profiles, `/etc/kbi/sampling/<server>.json`, written by
//! kbi-apply from policy's requests (architecture.md section 5). Loaded by
//! the kernel and enforced from Phase 11.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::Value;
use tracing::{info, warn};

/// A sampling profile loaded from `/etc/kbi/sampling/<server>.json`.
///
/// Defines sampling constraints for a server's tools. Enforced from Phase 11
/// (ADR-0018 d7 to d10).
#[derive(Debug, Clone, Deserialize)]
pub struct SamplingProfile {
    pub server: String,
    #[serde(default)]
    pub ring: u8,
    #[serde(default)]
    pub sampling_enabled: bool,
    #[serde(default)]
    pub tools_with_sampling: HashMap<String, Value>,
    #[serde(default)]
    pub tools_without_sampling: Vec<String>,
    #[serde(default)]
    pub limits: Option<Value>,
    /// Capture remaining fields for forward compatibility.
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

impl SamplingProfile {
    /// `tools_with_sampling[<tool>].max_tokens`, falling back to
    /// `limits.max_tokens_per_call`.
    pub fn tool_max_tokens(&self, tool: &str) -> Option<u64> {
        if let Some(per_tool) = self
            .tools_with_sampling
            .get(tool)
            .and_then(|v| v.get("max_tokens"))
            .and_then(|v| v.as_u64())
        {
            return Some(per_tool);
        }
        self.limits
            .as_ref()
            .and_then(|l| l.get("max_tokens_per_call"))
            .and_then(|v| v.as_u64())
    }

    /// `tools_with_sampling[<tool>].max_rounds`, falling back to
    /// `limits.max_rounds_per_invocation`.
    pub fn tool_max_rounds(&self, tool: &str) -> Option<u32> {
        if let Some(per_tool) = self
            .tools_with_sampling
            .get(tool)
            .and_then(|v| v.get("max_rounds"))
            .and_then(|v| v.as_u64())
        {
            return Some(per_tool as u32);
        }
        self.limits
            .as_ref()
            .and_then(|l| l.get("max_rounds_per_invocation"))
            .and_then(|v| v.as_u64())
            .map(|n| n as u32)
    }

    /// Is the given tool in the sampling allowlist?
    pub fn tool_allowed_for_sampling(&self, tool: &str) -> bool {
        self.tools_with_sampling.contains_key(tool)
    }

    /// `confirmation.required` — defaults to true (safer default) when missing.
    pub fn confirmation_required(&self) -> bool {
        self.extra
            .get("confirmation")
            .and_then(|c| c.get("required"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true)
    }

    /// `confirmation.first_only` — defaults to false when missing.
    pub fn confirmation_first_only(&self) -> bool {
        self.extra
            .get("confirmation")
            .and_then(|c| c.get("first_only"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }

    /// `content_policy.max_message_chars` — None means no limit.
    pub fn max_message_chars(&self) -> Option<usize> {
        self.extra
            .get("content_policy")
            .and_then(|cp| cp.get("max_message_chars"))
            .and_then(|v| v.as_u64())
            .map(|n| n as usize)
    }

    /// `content_policy.system_prompt_allowed` — defaults to false (conservative).
    pub fn system_prompt_allowed(&self) -> bool {
        self.extra
            .get("content_policy")
            .and_then(|cp| cp.get("system_prompt_allowed"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }
}

/// Load all sampling profiles from a directory.
///
/// Reads each `*.json` file, warns on parse failure, returns the
/// successfully parsed profiles. Returns empty vec if the directory
/// doesn't exist.
pub fn load_sampling_profiles(dir: &Path) -> Vec<SamplingProfile> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            warn!(path = %dir.display(), error = %e, "sampling profiles directory not found");
            return vec![];
        }
    };

    let mut profiles = Vec::new();

    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                warn!(error = %e, "failed to read sampling directory entry");
                continue;
            }
        };

        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }

        match load_single_profile(&path) {
            Ok(profile) => {
                info!(
                    server = %profile.server,
                    sampling_enabled = profile.sampling_enabled,
                    "loaded sampling profile"
                );
                profiles.push(profile);
            }
            Err(e) => {
                warn!(path = %path.display(), error = %e, "failed to load sampling profile");
            }
        }
    }

    info!(count = profiles.len(), "sampling profiles loaded");
    profiles
}

fn load_single_profile(path: &Path) -> Result<SamplingProfile> {
    let contents = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    // Strip comments (JSON doesn't support them, but the arch doc examples use //).
    let stripped: String = contents
        .lines()
        .map(|line| {
            if let Some(idx) = line.find("//") {
                &line[..idx]
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let profile: SamplingProfile =
        serde_json::from_str(&stripped).with_context(|| "invalid sampling profile JSON")?;
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampling_profile_deserialize() {
        // Matches the architecture doc Section 5 example.
        let json = r#"{
            "server": "postgres",
            "ring": 1,
            "sampling_enabled": true,
            "tools_with_sampling": {
                "analyze": {"purpose": "Interpret query results", "max_tokens": 2000}
            },
            "tools_without_sampling": ["query", "list_tables"],
            "limits": {"max_tokens_per_call": 2000, "max_rounds_per_invocation": 3}
        }"#;

        let profile: SamplingProfile = serde_json::from_str(json).unwrap();
        assert_eq!(profile.server, "postgres");
        assert_eq!(profile.ring, 1);
        assert!(profile.sampling_enabled);
        assert_eq!(profile.tools_with_sampling.len(), 1);
        assert_eq!(profile.tools_without_sampling.len(), 2);
        assert!(profile.limits.is_some());
    }

    #[test]
    fn sampling_profile_accessors() {
        // Matches the full postgres example from arch doc Section 5.
        let json = r#"{
            "server": "postgres",
            "ring": 1,
            "sampling_enabled": true,
            "tools_with_sampling": {
                "analyze": {"max_tokens": 1500, "max_rounds": 5}
            },
            "tools_without_sampling": [],
            "limits": {"max_tokens_per_call": 2000, "max_rounds_per_invocation": 3},
            "confirmation": {"required": true, "first_only": false},
            "content_policy": {
                "system_prompt_allowed": true,
                "max_message_chars": 10000
            }
        }"#;
        let profile: SamplingProfile = serde_json::from_str(json).unwrap();

        // Per-tool overrides fall through to global.
        assert_eq!(profile.tool_max_tokens("analyze"), Some(1500));
        assert_eq!(profile.tool_max_tokens("other"), Some(2000));
        assert_eq!(profile.tool_max_rounds("analyze"), Some(5));
        assert_eq!(profile.tool_max_rounds("other"), Some(3));

        assert!(profile.tool_allowed_for_sampling("analyze"));
        assert!(!profile.tool_allowed_for_sampling("query"));

        assert!(profile.confirmation_required());
        assert!(!profile.confirmation_first_only());
        assert_eq!(profile.max_message_chars(), Some(10000));
        assert!(profile.system_prompt_allowed());
    }

    #[test]
    fn sampling_profile_ring2_defaults() {
        let json = r#"{
            "server": "sketchybot",
            "ring": 2,
            "sampling_enabled": false
        }"#;
        let profile: SamplingProfile = serde_json::from_str(json).unwrap();
        // Conservative defaults elsewhere.
        assert!(profile.confirmation_required());
        assert!(!profile.system_prompt_allowed());
        assert_eq!(profile.max_message_chars(), None);
    }

    #[test]
    fn sampling_profile_minimal() {
        let json = r#"{"server": "test", "sampling_enabled": false}"#;
        let profile: SamplingProfile = serde_json::from_str(json).unwrap();
        assert_eq!(profile.server, "test");
        assert!(!profile.sampling_enabled);
        assert_eq!(profile.ring, 0);
    }

    #[test]
    fn load_sampling_profiles_missing_dir() {
        let profiles = load_sampling_profiles(Path::new("/nonexistent/path"));
        assert!(profiles.is_empty());
    }

    #[test]
    fn load_sampling_profiles_with_files() {
        let dir = tempfile::tempdir().unwrap();

        // Valid profile.
        std::fs::write(
            dir.path().join("test.json"),
            r#"{"server": "test", "sampling_enabled": true}"#,
        )
        .unwrap();

        // Invalid JSON (should be skipped with warning).
        std::fs::write(dir.path().join("bad.json"), "not json").unwrap();

        // Non-JSON file (should be ignored).
        std::fs::write(dir.path().join("readme.txt"), "ignore me").unwrap();

        let profiles = load_sampling_profiles(dir.path());
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].server, "test");
    }
}
