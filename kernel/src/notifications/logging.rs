use crate::jsonrpc::types::Notification;

/// Handle a server's `notifications/message` (MCP logging) — emit via tracing.
///
/// MCP log levels: debug, info, notice, warning, error, critical, alert, emergency.
/// We map these to tracing levels and emit with the server name as context.
pub fn handle_server_logging(notif: &Notification, server_name: &str) {
    let params = match notif.params.as_ref() {
        Some(p) => p,
        None => return,
    };

    let level = params
        .get("level")
        .and_then(|v| v.as_str())
        .unwrap_or("info");

    let data = params.get("data");
    let message = data
        .and_then(|d| d.as_str())
        .or_else(|| data.map(|d| d.to_string()).as_deref().map(|_| ""))
        .unwrap_or("");

    // Format the data as a string for logging.
    let data_str = match data {
        Some(d) if d.is_string() => d.as_str().unwrap_or("").to_string(),
        Some(d) => d.to_string(),
        None => String::new(),
    };

    match level {
        "debug" => {
            tracing::debug!(server = %server_name, data = %data_str, "server log");
        }
        "info" => {
            tracing::info!(server = %server_name, data = %data_str, "server log");
        }
        "notice" => {
            tracing::info!(server = %server_name, level = "notice", data = %data_str, "server log");
        }
        "warning" => {
            tracing::warn!(server = %server_name, data = %data_str, "server log");
        }
        "error" => {
            tracing::error!(server = %server_name, data = %data_str, "server log");
        }
        "critical" | "alert" | "emergency" => {
            tracing::error!(server = %server_name, level = %level, data = %data_str, "server log");
        }
        _ => {
            tracing::info!(server = %server_name, level = %level, data = %data_str, "server log");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn handles_all_log_levels() {
        // Verify no panics for all MCP log levels.
        for level in &[
            "debug", "info", "notice", "warning", "error", "critical", "alert", "emergency",
            "unknown",
        ] {
            let notif = Notification {
                jsonrpc: "2.0".into(),
                method: "notifications/message".into(),
                params: Some(json!({
                    "level": level,
                    "data": format!("test message at {level}"),
                })),
            };
            handle_server_logging(&notif, "test-server");
        }
    }

    #[test]
    fn handles_missing_params() {
        let notif = Notification {
            jsonrpc: "2.0".into(),
            method: "notifications/message".into(),
            params: None,
        };
        handle_server_logging(&notif, "test-server");
    }

    #[test]
    fn handles_structured_data() {
        let notif = Notification {
            jsonrpc: "2.0".into(),
            method: "notifications/message".into(),
            params: Some(json!({
                "level": "info",
                "data": { "query": "SELECT 1", "duration_ms": 42 },
            })),
        };
        handle_server_logging(&notif, "postgres");
    }
}
