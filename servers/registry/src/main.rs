mod package;
mod repository;
mod resources;
mod skill_stub;
mod tools;

use std::io::{self, BufRead, Write};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tracing::{debug, error, info};

// ---------------------------------------------------------------------------
// Minimal JSON-RPC 2.0 types (duplicated from kernel to avoid shared crate)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    Number(i64),
    String(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub jsonrpc: String,
    pub id: RequestId,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Response {
    pub jsonrpc: String,
    pub id: RequestId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl Response {
    fn success(id: RequestId, result: Value) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id,
            result: Some(result),
            error: None,
        }
    }

    fn error(id: RequestId, code: i64, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id,
            result: None,
            error: Some(RpcError {
                code,
                message: message.into(),
                data: None,
            }),
        }
    }

    fn error_with_data(id: RequestId, code: i64, message: impl Into<String>, data: Value) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id,
            result: None,
            error: Some(RpcError {
                code,
                message: message.into(),
                data: Some(data),
            }),
        }
    }
}

// ---------------------------------------------------------------------------
// Server configuration (from environment or defaults)
// ---------------------------------------------------------------------------

/// All file paths are configurable via environment variables for testability.
pub struct ServerConfig {
    /// Root directory for package storage (`/var/lib/kbi/registry`).
    pub registry_dir: String,
    /// Directory for audit log and metadata state.
    pub state_dir: String,
}

impl ServerConfig {
    fn from_env() -> Self {
        Self {
            registry_dir: std::env::var("KBI_REGISTRY_DIR")
                .unwrap_or_else(|_| "/var/lib/kbi/registry".into()),
            state_dir: std::env::var("KBI_REGISTRY_STATE_DIR")
                .unwrap_or_else(|_| "/var/lib/kbi/registry/state".into()),
        }
    }
}

// ---------------------------------------------------------------------------
// MCP protocol constants
// ---------------------------------------------------------------------------

const MCP_PROTOCOL_VERSION: &str = "2025-11-25";
const SERVER_NAME: &str = "registry";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

// ---------------------------------------------------------------------------
// Main entry point
// ---------------------------------------------------------------------------

fn main() -> Result<()> {
    // Initialize logging to stderr (stdout is the MCP transport).
    tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    info!("kbi-registry server starting");

    let config = ServerConfig::from_env();
    let stdin = io::stdin();
    let stdout = io::stdout();

    run_server(stdin.lock(), stdout.lock(), config)
}

/// Main server loop: read newline-delimited JSON from input, write responses to output.
fn run_server(input: impl BufRead, mut output: impl Write, config: ServerConfig) -> Result<()> {
    let mut initialized = false;

    for line in input.lines() {
        let line = line?;
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        debug!(raw = %line, "received message");

        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                error!(error = %e, "failed to parse JSON-RPC message");
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": "Parse error", "data": e.to_string() }
                });
                write_message(&mut output, &resp)?;
                continue;
            }
        };

        let has_id = msg.get("id").is_some();
        let has_method = msg.get("method").is_some();

        if has_method && !has_id {
            // Notification — no response expected.
            let method = msg["method"].as_str().unwrap_or("");
            handle_notification(method, &mut initialized);
            continue;
        }

        if has_method && has_id {
            // Request — must respond.
            let request: Request = match serde_json::from_value(msg) {
                Ok(r) => r,
                Err(e) => {
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": null,
                        "error": { "code": -32600, "message": "Invalid Request", "data": e.to_string() }
                    });
                    write_message(&mut output, &resp)?;
                    continue;
                }
            };

            let response = handle_request(request, &config);
            write_message(&mut output, &response)?;
            continue;
        }

        debug!("received non-request/non-notification message, ignoring");
    }

    info!("input stream closed, shutting down");
    Ok(())
}

fn handle_notification(method: &str, initialized: &mut bool) {
    match method {
        "notifications/initialized" => {
            *initialized = true;
            info!("received initialized notification — server ready");
        }
        other => {
            debug!(method = %other, "ignoring unknown notification");
        }
    }
}

fn handle_request(request: Request, config: &ServerConfig) -> Value {
    let response = match request.method.as_str() {
        "initialize" => handle_initialize(request.id),
        "ping" => Response::success(request.id, json!({})),
        "tools/list" => handle_tools_list(request.id),
        "tools/call" => handle_tools_call(request, config),
        "resources/list" => handle_resources_list(request.id, config),
        "resources/read" => handle_resources_read(request, config),
        other => Response::error(request.id, -32601, format!("Method not found: {other}")),
    };

    serde_json::to_value(response).unwrap_or_else(|e| {
        json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": { "code": -32603, "message": "Internal error", "data": e.to_string() }
        })
    })
}

fn handle_initialize(id: RequestId) -> Response {
    info!("handling initialize request");
    Response::success(
        id,
        json!({
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {
                "tools": { "listChanged": false },
                "resources": { "subscribe": false, "listChanged": false },
            },
            "serverInfo": {
                "name": SERVER_NAME,
                "version": SERVER_VERSION,
            },
        }),
    )
}

fn handle_tools_list(id: RequestId) -> Response {
    Response::success(id, json!({ "tools": tools::tool_definitions() }))
}

fn handle_tools_call(request: Request, config: &ServerConfig) -> Response {
    let params = request.params.unwrap_or(json!({}));
    let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let arguments = params.get("arguments").cloned().unwrap_or(json!({}));

    info!(tool = %tool_name, "handling tool call");

    let result = match tool_name {
        "install" => tools::handle_install(&arguments, config),
        "uninstall" => tools::handle_uninstall(&arguments, config),
        "search" => tools::handle_search(&arguments, config),
        "get_manifest" => tools::handle_get_manifest(&arguments, config),
        "list_installed" => tools::handle_list_installed(config),
        "update" => tools::handle_update(&arguments, config),
        "validate_package" => tools::handle_validate_package(&arguments),
        _ => Err(anyhow::anyhow!("unknown tool: {tool_name}")),
    };

    match result {
        Ok(content) => Response::success(
            request.id,
            json!({
                "content": [{ "type": "text", "text": content }]
            }),
        ),
        Err(e) => Response::error_with_data(
            request.id,
            -32603,
            "Tool execution failed",
            json!(e.to_string()),
        ),
    }
}

fn handle_resources_list(id: RequestId, _config: &ServerConfig) -> Response {
    Response::success(
        id,
        json!({ "resources": resources::resource_definitions() }),
    )
}

fn handle_resources_read(request: Request, config: &ServerConfig) -> Response {
    let uri = request
        .params
        .as_ref()
        .and_then(|p| p.get("uri"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    match resources::read_resource(uri, config) {
        Some(content) => Response::success(
            request.id,
            json!({
                "contents": [{
                    "uri": uri,
                    "mimeType": "text/markdown",
                    "text": content,
                }]
            }),
        ),
        None => Response::error(request.id, -32602, format!("Unknown resource: {uri}")),
    }
}

/// Write a JSON value as a newline-delimited message.
fn write_message(output: &mut impl Write, msg: &Value) -> Result<()> {
    let serialized = serde_json::to_string(msg)?;
    output.write_all(serialized.as_bytes())?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn test_config() -> ServerConfig {
        ServerConfig {
            registry_dir: "/tmp/kbi-test/registry".into(),
            state_dir: "/tmp/kbi-test/registry/state".into(),
        }
    }

    fn run_with_input(input: &str) -> String {
        let cursor = Cursor::new(input.as_bytes().to_vec());
        let mut output = Vec::new();
        run_server(cursor, &mut output, test_config()).unwrap();
        String::from_utf8(output).unwrap()
    }

    #[test]
    fn initialize_handshake() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"kbi-kernel","version":"0.1.0"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
        );
        let output = run_with_input(input);
        let lines: Vec<&str> = output.trim().split('\n').collect();
        assert_eq!(lines.len(), 1);

        let resp: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(resp["id"], 1);
        assert!(resp["result"]["protocolVersion"].is_string());
        assert_eq!(resp["result"]["serverInfo"]["name"], "registry");
    }

    #[test]
    fn tools_list_returns_definitions() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"0.1.0"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
            "\n",
        );
        let output = run_with_input(input);
        let lines: Vec<&str> = output.trim().split('\n').collect();
        assert_eq!(lines.len(), 2);

        let resp: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(resp["id"], 2);
        let tool_list = resp["result"]["tools"].as_array().unwrap();
        assert!(!tool_list.is_empty());

        let names: Vec<&str> = tool_list
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(names.contains(&"install"));
        assert!(names.contains(&"uninstall"));
        assert!(names.contains(&"list_installed"));
        assert!(names.contains(&"validate_package"));
    }

    #[test]
    fn ping_response() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"0.1.0"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":99,"method":"ping"}"#,
            "\n",
        );
        let output = run_with_input(input);
        let lines: Vec<&str> = output.trim().split('\n').collect();
        let resp: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(resp["id"], 99);
        assert_eq!(resp["result"], json!({}));
    }

    #[test]
    fn unknown_method_returns_error() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"0.1.0"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"bogus/method"}"#,
            "\n",
        );
        let output = run_with_input(input);
        let lines: Vec<&str> = output.trim().split('\n').collect();
        let resp: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(resp["id"], 2);
        assert!(resp["error"].is_object());
        assert_eq!(resp["error"]["code"], -32601);
    }
}
