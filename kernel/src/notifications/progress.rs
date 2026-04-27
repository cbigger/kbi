use serde_json::{json, Value};
use tracing::{debug, warn};

use crate::jsonrpc::types::{Message, Notification};
use crate::router::id_map::IdMap;
use crate::socket::stream::FramedWriter;

/// Handle a server's `notifications/progress` — map the progress token and forward
/// to the originating agent.
///
/// The server sends a progress notification with the kernel-assigned progress token.
/// We look up the original agent's token and agent ID, rewrite, and forward.
pub async fn handle_server_progress(
    notif: &Notification,
    server_name: &str,
    id_map: &IdMap,
    agent_writers: &mut std::collections::HashMap<u64, FramedWriter>,
) {
    let kernel_token = match extract_progress_token(notif) {
        Some(t) => t,
        None => {
            warn!(server = %server_name, "progress notification missing progressToken");
            return;
        }
    };

    let (_, pending) = match id_map.find_by_progress_token(&kernel_token) {
        Some(found) => found,
        None => {
            debug!(
                server = %server_name,
                token = %kernel_token,
                "progress notification for unknown token (request may have completed)"
            );
            return;
        }
    };

    let agent_id = match pending.agent_id {
        Some(id) => id,
        None => {
            debug!(server = %server_name, "progress for kernel-internal request, ignoring");
            return;
        }
    };

    let agent_token = match &pending.progress_token {
        Some(t) => t.clone(),
        None => {
            debug!(server = %server_name, "no agent progress token stored, ignoring");
            return;
        }
    };

    // Build the forwarded notification with the agent's original token.
    let mut params = notif.params.clone().unwrap_or(json!({}));
    if let Some(obj) = params.as_object_mut() {
        obj.insert("progressToken".into(), agent_token);
    }

    let agent_notif = Notification {
        jsonrpc: "2.0".into(),
        method: crate::mcp::protocol::NOTIF_PROGRESS.into(),
        params: Some(params),
    };

    debug!(
        server = %server_name,
        agent_id = agent_id,
        "forwarding progress notification to agent"
    );

    if let Some(writer) = agent_writers.get_mut(&agent_id) {
        if let Err(e) = writer.write_message(&Message::Notification(agent_notif)).await {
            warn!(
                agent_id = agent_id,
                error = %e,
                "failed to forward progress notification to agent"
            );
        }
    }
}

/// Extract the `progressToken` string from a progress notification's params.
fn extract_progress_token(notif: &Notification) -> Option<String> {
    let params = notif.params.as_ref()?;
    let token = params.get("progressToken")?;

    // MCP progress tokens can be string or integer; we use strings internally.
    if let Some(s) = token.as_str() {
        Some(s.to_string())
    } else if let Some(n) = token.as_i64() {
        Some(n.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_string_token() {
        let notif = Notification {
            jsonrpc: "2.0".into(),
            method: "notifications/progress".into(),
            params: Some(json!({
                "progressToken": "kbi-42",
                "progress": 50,
                "total": 100,
            })),
        };
        assert_eq!(extract_progress_token(&notif), Some("kbi-42".into()));
    }

    #[test]
    fn extract_integer_token() {
        let notif = Notification {
            jsonrpc: "2.0".into(),
            method: "notifications/progress".into(),
            params: Some(json!({
                "progressToken": 42,
                "progress": 50,
            })),
        };
        assert_eq!(extract_progress_token(&notif), Some("42".into()));
    }

    #[test]
    fn extract_missing_token() {
        let notif = Notification {
            jsonrpc: "2.0".into(),
            method: "notifications/progress".into(),
            params: Some(json!({ "progress": 50 })),
        };
        assert_eq!(extract_progress_token(&notif), None);
    }
}
