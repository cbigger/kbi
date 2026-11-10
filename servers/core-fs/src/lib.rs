//! Core-fs: an agent's own files (ADR-0003, ADR-0014 d10 to d13).
//!
//! One instance runs per agent, as that agent's account, so ordinary Unix
//! permissions and the unit's sandbox decide what it can reach: core-fs adds
//! no access rules of its own. Phase 2 provides the read tools `read_file`
//! and `list_directory`, and the `skill://core-fs/SKILL.md` usage guide.
//! Phase 5 adds `search_files`, `grep`, and the exec-gated `write_file` and
//! `execute_command`.

use std::path::{Path, PathBuf};

use kbi_server::{Handler, RequestContext, RpcError};
use serde_json::{json, Value};

/// The MCP revision core-fs speaks (ADR-0018 d15).
pub const PROTOCOL_VERSION: &str = "2025-11-25";
/// Largest file `read_file` returns.
pub const MAX_READ_BYTES: u64 = 1024 * 1024;
pub const SKILL_URI: &str = "skill://core-fs/SKILL.md";
const SKILL: &str = include_str!("skill.md");

/// MCP's code for a resource that does not exist.
const RESOURCE_NOT_FOUND: i64 = -32002;

pub struct CoreFs {
    /// Relative paths are resolved against this: the account's home.
    home: PathBuf,
}

impl CoreFs {
    pub fn new(home: impl Into<PathBuf>) -> Self {
        CoreFs { home: home.into() }
    }

    /// From `$HOME`, which the per-agent drop-in sets (ADR-0014 d10), or the
    /// working directory.
    pub fn from_env() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("/"));
        CoreFs::new(home)
    }

    /// Absolute paths as given; `~` and relative paths from the home.
    fn resolve(&self, path: &str) -> PathBuf {
        if path.is_empty() || path == "~" {
            return self.home.clone();
        }
        if let Some(rest) = path.strip_prefix("~/") {
            return self.home.join(rest);
        }
        let p = Path::new(path);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            self.home.join(p)
        }
    }

    async fn read_file(&self, path: &str) -> Value {
        let resolved = self.resolve(path);
        let shown = resolved.display();
        let meta = match tokio::fs::metadata(&resolved).await {
            Ok(m) => m,
            Err(e) => return tool_error(format!("{shown}: {e}")),
        };
        if meta.is_dir() {
            return tool_error(format!("{shown} is a directory; use list_directory"));
        }
        if meta.len() > MAX_READ_BYTES {
            return tool_error(format!(
                "{shown} is {} bytes; read_file returns files up to {MAX_READ_BYTES} bytes",
                meta.len()
            ));
        }
        match tokio::fs::read(&resolved).await {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => tool_text(text),
                Err(_) => tool_error(format!("{shown} is not UTF-8 text")),
            },
            Err(e) => tool_error(format!("{shown}: {e}")),
        }
    }

    async fn list_directory(&self, path: &str) -> Value {
        let resolved = self.resolve(path);
        let shown = resolved.display().to_string();
        let mut dir = match tokio::fs::read_dir(&resolved).await {
            Ok(d) => d,
            Err(e) => return tool_error(format!("{shown}: {e}")),
        };
        let mut entries = Vec::new();
        loop {
            match dir.next_entry().await {
                Ok(Some(entry)) => {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    // Not following symlinks: a link is reported as a link.
                    let (kind, size) = match tokio::fs::symlink_metadata(entry.path()).await {
                        Ok(m) if m.is_dir() => ("dir", None),
                        Ok(m) if m.is_file() => ("file", Some(m.len())),
                        Ok(m) if m.file_type().is_symlink() => ("symlink", None),
                        _ => ("other", None),
                    };
                    entries.push((name, kind, size));
                }
                Ok(None) => break,
                Err(e) => return tool_error(format!("{shown}: {e}")),
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let text = entries
            .iter()
            .map(|(name, kind, size)| match (kind, size) {
                (&"dir", _) => format!("{name}/"),
                (&"file", Some(n)) => format!("{name} ({n} bytes)"),
                (&"symlink", _) => format!("{name}@"),
                _ => name.clone(),
            })
            .collect::<Vec<_>>()
            .join("\n");
        let structured: Vec<Value> = entries
            .iter()
            .map(|(name, kind, size)| match size {
                Some(n) => json!({ "name": name, "type": kind, "size": n }),
                None => json!({ "name": name, "type": kind }),
            })
            .collect();
        json!({
            "content": [{ "type": "text", "text": text }],
            "structuredContent": { "path": shown, "entries": structured },
        })
    }
}

fn tool_text(text: String) -> Value {
    json!({ "content": [{ "type": "text", "text": text }] })
}

/// A tool error the model can act on (MCP: tool errors are results).
fn tool_error(text: String) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

fn path_schema(description: &str) -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": description }
        },
        "additionalProperties": false
    })
}

fn tools() -> Value {
    let mut read = path_schema("Absolute, or relative to your home directory.");
    read["required"] = json!(["path"]);
    json!({ "tools": [
        {
            "name": "read_file",
            "description": "Read a UTF-8 text file, up to 1 MiB.",
            "inputSchema": read,
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "list_directory",
            "description": "List a directory's entries with their types and sizes. Defaults to your home directory.",
            "inputSchema": path_schema("Absolute, or relative to your home directory."),
            "annotations": { "readOnlyHint": true }
        }
    ]})
}

impl Handler for CoreFs {
    async fn handle_request(
        &self,
        _ctx: RequestContext,
        method: String,
        params: Value,
    ) -> Result<Value, RpcError> {
        match method.as_str() {
            "initialize" => Ok(json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": { "tools": {}, "resources": {} },
                "serverInfo": { "name": "core-fs", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Your own files, read as your own account. See read_skill for details."
            })),
            "tools/list" => Ok(tools()),
            "tools/call" => {
                let path = params["arguments"]["path"].as_str().unwrap_or_default();
                match params["name"].as_str() {
                    Some("read_file") if path.is_empty() => {
                        Ok(tool_error("read_file needs a path".into()))
                    }
                    Some("read_file") => Ok(self.read_file(path).await),
                    Some("list_directory") => Ok(self.list_directory(path).await),
                    Some(other) => Err(RpcError::invalid_params(format!("unknown tool: {other}"))),
                    None => Err(RpcError::invalid_params("missing tool name")),
                }
            }
            "resources/list" => Ok(json!({ "resources": [{
                "uri": SKILL_URI,
                "name": "core-fs usage guide",
                "mimeType": "text/markdown"
            }]})),
            "resources/read" => match params["uri"].as_str() {
                Some(SKILL_URI) => Ok(json!({ "contents": [{
                    "uri": SKILL_URI,
                    "mimeType": "text/markdown",
                    "text": SKILL
                }]})),
                Some(uri) => Err(RpcError::new(
                    RESOURCE_NOT_FOUND,
                    format!("resource not found: {uri}"),
                )),
                None => Err(RpcError::invalid_params("missing uri")),
            },
            other => Err(RpcError::method_not_found(other)),
        }
    }
}
