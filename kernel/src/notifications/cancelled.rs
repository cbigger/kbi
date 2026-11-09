use serde_json::json;
use tracing::{debug, warn};

use crate::jsonrpc::types::{Message, Notification, RequestId};
use crate::old_router::id_map::IdMap;
use crate::socket::stream::FramedWriter;

/// Handle an agent's `notifications/cancelled` — propagate to the target server.
///
/// The agent sends their original request ID. We look it up in the IdMap to find
/// the kernel-assigned ID and target server, then forward the cancellation.
pub async fn handle_agent_cancelled(
    notif: &Notification,
    agent_id: u64,
    id_map: &IdMap,
    server_writers: &mut std::collections::HashMap<String, FramedWriter>,
) {
    let original_id = match extract_request_id(notif) {
        Some(id) => id,
        None => {
            warn!(
                agent_id = agent_id,
                "cancelled notification missing requestId"
            );
            return;
        }
    };

    let (kernel_id, pending) = match id_map.find_by_original_id(agent_id, &original_id) {
        Some(found) => found,
        None => {
            debug!(
                agent_id = agent_id,
                original_id = %original_id,
                "cancelled notification for unknown request (may have already completed)"
            );
            return;
        }
    };

    let server_name = pending.server_name.clone();
    let kernel_id = kernel_id.clone();

    debug!(
        agent_id = agent_id,
        original_id = %original_id,
        kernel_id = %kernel_id,
        server = %server_name,
        "propagating cancellation to server"
    );

    let cancel_notif = Notification {
        jsonrpc: "2.0".into(),
        method: crate::mcp::protocol::NOTIF_CANCELLED.into(),
        params: Some(json!({
            "requestId": kernel_id,
            "reason": notif.params.as_ref()
                .and_then(|p| p.get("reason"))
                .cloned()
                .unwrap_or(json!("cancelled by agent")),
        })),
    };

    if let Some(writer) = server_writers.get_mut(&server_name) {
        if let Err(e) = writer
            .write_message(&Message::Notification(cancel_notif))
            .await
        {
            warn!(
                server = %server_name,
                error = %e,
                "failed to forward cancellation to server"
            );
        }
    } else {
        debug!(server = %server_name, "server not connected, cancellation dropped");
    }
}

/// Extract the `requestId` from a cancelled notification's params.
fn extract_request_id(notif: &Notification) -> Option<RequestId> {
    let params = notif.params.as_ref()?;
    let id_val = params.get("requestId")?;

    if let Some(n) = id_val.as_i64() {
        Some(RequestId::Number(n))
    } else {
        id_val.as_str().map(|s| RequestId::String(s.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_numeric_request_id() {
        let notif = Notification {
            jsonrpc: "2.0".into(),
            method: "notifications/cancelled".into(),
            params: Some(json!({ "requestId": 42 })),
        };
        assert_eq!(extract_request_id(&notif), Some(RequestId::Number(42)));
    }

    #[test]
    fn extract_string_request_id() {
        let notif = Notification {
            jsonrpc: "2.0".into(),
            method: "notifications/cancelled".into(),
            params: Some(json!({ "requestId": "abc-123" })),
        };
        assert_eq!(
            extract_request_id(&notif),
            Some(RequestId::String("abc-123".into()))
        );
    }

    #[test]
    fn extract_missing_request_id() {
        let notif = Notification {
            jsonrpc: "2.0".into(),
            method: "notifications/cancelled".into(),
            params: Some(json!({})),
        };
        assert_eq!(extract_request_id(&notif), None);
    }
}
