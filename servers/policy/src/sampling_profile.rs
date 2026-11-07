use std::path::Path;

use anyhow::{Context, Result};
use serde_json::json;
use tracing::info;

use crate::manifest::Manifest;
use crate::ServerConfig;

/// Generate and write a sampling profile JSON for an installed server.
///
/// Returns the path of the written profile.
pub fn generate(manifest: &Manifest, ring: u8, config: &ServerConfig) -> Result<String> {
    let name = &manifest.name;
    let profile = build_profile(manifest, ring);

    std::fs::create_dir_all(&config.sampling_dir)
        .with_context(|| format!("failed to create sampling dir {}", config.sampling_dir))?;

    let path = Path::new(&config.sampling_dir).join(format!("{name}.json"));
    let content = serde_json::to_string_pretty(&profile)?;
    std::fs::write(&path, &content)
        .with_context(|| format!("failed to write sampling profile to {}", path.display()))?;

    info!(server = %name, ring = ring, path = %path.display(), "sampling profile generated");

    Ok(path.to_string_lossy().into_owned())
}

fn build_profile(manifest: &Manifest, ring: u8) -> serde_json::Value {
    let name = &manifest.name;

    // Ring 2 always gets sampling disabled.
    if ring == 2 {
        return json!({
            "server": name,
            "ring": ring,
            "sampling_enabled": false,
            "elicitation_enabled": false,
            "_note": "Sampling denied by ring 2 default policy. Admin override required.",
            "_override_command": format!("kbi sampling enable {name} --i-understand-the-risks"),
        });
    }

    // Elicitation is declared per tool like sampling (ADR-0007 d21).
    let mut tools_with_elicitation = serde_json::Map::new();
    for tool in manifest.tools.iter().filter(|t| t.elicitation) {
        tools_with_elicitation.insert(
            tool.name.clone(),
            json!({
                "purpose": tool.description.as_deref().unwrap_or(""),
            }),
        );
    }
    let elicitation_enabled = !tools_with_elicitation.is_empty();

    // Check if any tools require sampling.
    let has_sampling = manifest.tools.iter().any(|t| t.sampling);

    if !has_sampling {
        return json!({
            "server": name,
            "ring": ring,
            "sampling_enabled": false,
            "elicitation_enabled": elicitation_enabled,
            "tools_with_elicitation": tools_with_elicitation,
        });
    }

    let sampling = manifest.sampling.as_ref();

    // Build tools_with_sampling map.
    let mut tools_with = serde_json::Map::new();
    let mut tools_without = Vec::new();

    for tool in &manifest.tools {
        if tool.sampling {
            let limits = sampling.map(|s| &s.limits);
            tools_with.insert(
                tool.name.clone(),
                json!({
                    "purpose": tool.description.as_deref().unwrap_or(""),
                    "max_tokens": limits.map(|l| l.max_tokens_per_call).unwrap_or(2000),
                    "max_rounds": limits.map(|l| l.max_rounds_per_invocation).unwrap_or(3),
                }),
            );
        } else {
            tools_without.push(tool.name.clone());
        }
    }

    let limits = sampling.map(|s| &s.limits);
    let tool_use = sampling.map(|s| &s.tool_use_in_sampling);
    let content = sampling.map(|s| &s.content_inspection);

    json!({
        "server": name,
        "ring": ring,
        "sampling_enabled": true,

        "tools_with_sampling": tools_with,
        "tools_without_sampling": tools_without,

        "limits": {
            "max_tokens_per_call": limits.map(|l| l.max_tokens_per_call).unwrap_or(2000),
            "max_rounds_per_invocation": limits.map(|l| l.max_rounds_per_invocation).unwrap_or(3),
            "max_concurrent": limits.map(|l| l.max_concurrent_sampling).unwrap_or(1),
            "session_token_budget": null,
        },

        "tool_use_policy": {
            "allowed_in_response": tool_use.map(|t| t.allowed).unwrap_or(false),
            "scope": if tool_use.map(|t| t.own_tools_only).unwrap_or(true) { "own_only" } else { "any" },
            "cross_service": "never",
        },

        "content_policy": {
            "system_prompt_allowed": content.map(|c| c.allow_system_prompt).unwrap_or(true),
            "max_message_chars": content.map(|c| c.max_message_length).unwrap_or(10000),
        },

        "elicitation_enabled": elicitation_enabled,
        "tools_with_elicitation": tools_with_elicitation,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest;

    #[test]
    fn ring2_sampling_disabled() {
        let yaml = r#"
name: bot
version: 1.0.0
description: "Bot."
runtime: { type: binary, entry: bin/bot, transport: socket }
trust: { minimum_ring: 2, network: { mode: none } }
tools:
  - name: run
resources:
  - uri: "skill://bot/SKILL.md"
"#;
        let m = manifest::parse(yaml).unwrap();
        let profile = build_profile(&m, 2);
        assert_eq!(profile["sampling_enabled"], false);
        assert!(profile["_note"].as_str().unwrap().contains("ring 2"));
    }

    #[test]
    fn no_sampling_tools() {
        let yaml = r#"
name: simple
version: 1.0.0
description: "Simple."
runtime: { type: binary, entry: bin/s, transport: socket }
trust: { minimum_ring: 1, network: { mode: none } }
tools:
  - name: run
resources:
  - uri: "skill://simple/SKILL.md"
"#;
        let m = manifest::parse(yaml).unwrap();
        let profile = build_profile(&m, 1);
        assert_eq!(profile["sampling_enabled"], false);
    }

    #[test]
    fn full_sampling_profile() {
        let yaml = r#"
name: postgres
version: 2.1.0
description: "Postgres."
runtime: { type: binary, entry: bin/pg, transport: socket }
trust: { minimum_ring: 1, network: { mode: direct, destinations: ["127.0.0.1/32"] } }
tools:
  - name: query
  - name: analyze
    description: "Analyze data."
    sampling: true
sampling:
  tools_requiring_sampling: [analyze]
  limits:
    max_tokens_per_call: 2000
    max_rounds_per_invocation: 3
resources:
  - uri: "skill://postgres/SKILL.md"
"#;
        let m = manifest::parse(yaml).unwrap();
        let profile = build_profile(&m, 1);
        assert_eq!(profile["sampling_enabled"], true);
        assert!(profile["tools_with_sampling"]["analyze"].is_object());
        assert_eq!(profile["tools_without_sampling"][0], "query");
        assert_eq!(profile["tool_use_policy"]["cross_service"], "never");
        // Not enforceable or not designed: not shipped (ADR-0018 d9, d10).
        assert!(profile.get("confirmation").is_none());
        assert!(profile["content_policy"]
            .get("heuristic_inspection")
            .is_none());
        assert_eq!(profile["elicitation_enabled"], false);
    }
}
