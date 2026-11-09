use std::collections::HashMap;

use anyhow::{Context, Result};
use serde_json::Value;
use tracing::info;

use crate::jsonrpc::types::RequestId;
use crate::mcp::{handshake, protocol};
use crate::old_router::id_map::{IdMap, PendingRequest};
use crate::old_router::table::RoutingTable;
use crate::socket::stream::{FramedReader, FramedWriter};

use super::server_session::ServerSession;

/// Result of connecting to a server and completing the MCP handshake.
///
/// Returns the raw pieces so the caller can decide how to use them:
/// register in routing table, spawn reader tasks, store writers, etc.
pub struct ConnectResult {
    pub session: ServerSession,
    pub writer: FramedWriter,
    pub reader: FramedReader,
    pub tools: Vec<Value>,
}

/// Connect to a server, perform MCP handshake, and fetch tools/list.
///
/// Does NOT modify the routing table or spawn any tasks — the caller
/// is responsible for integrating the results into kernel state.
pub async fn connect_server(
    socket_path: &str,
    server_name: &str,
    id_map: &IdMap,
    is_system: bool,
) -> Result<ConnectResult> {
    let stream = crate::socket::connector::connect_to_server(socket_path, 10).await?;
    let (read_half, write_half) = stream.into_split();
    let mut reader = FramedReader::new(read_half);
    let mut writer = FramedWriter::new(write_half);

    // MCP handshake as client.
    let request_id = id_map.next_id();
    let server_info = handshake::handshake_as_client(&mut reader, &mut writer, request_id).await?;

    // Extract capabilities from server_info (initialize result).
    let capabilities = server_info
        .get("capabilities")
        .cloned()
        .unwrap_or(Value::Object(Default::default()));

    info!(
        server = %server_name,
        info = %server_info,
        "handshake complete with server"
    );

    // Fetch the server's tool list.
    let tools_request_id = id_map.next_id();
    let tools_req = crate::jsonrpc::types::Request::new(
        tools_request_id.clone(),
        protocol::METHOD_TOOLS_LIST,
        Some(serde_json::json!({})),
    );
    writer
        .write_message(&crate::jsonrpc::types::Message::Request(tools_req))
        .await
        .context("failed to send tools/list")?;

    let tools_response = reader
        .read_message()
        .await?
        .context("server closed before tools/list response")?;

    let tools = match tools_response {
        crate::jsonrpc::types::Message::Response(resp)
            if resp.id.as_ref() == Some(&tools_request_id) =>
        {
            if let Some(err) = resp.error {
                tracing::warn!(
                    server = %server_name,
                    error = %err.message,
                    "tools/list returned error"
                );
                vec![]
            } else {
                resp.result
                    .and_then(|r| r.get("tools").cloned())
                    .and_then(|t| t.as_array().cloned())
                    .unwrap_or_default()
            }
        }
        other => {
            tracing::warn!(server = %server_name, msg = ?other, "unexpected response to tools/list");
            vec![]
        }
    };

    info!(
        server = %server_name,
        tool_count = tools.len(),
        "received server tools"
    );

    let session = ServerSession::new(
        server_name.to_string(),
        socket_path.to_string(),
        server_info,
        capabilities,
        tools.len(),
        is_system,
    );

    Ok(ConnectResult {
        session,
        writer,
        reader,
        tools,
    })
}

/// Clean up kernel state when a server disconnects.
///
/// Removes the server from the routing table and sessions map, and returns
/// any orphaned pending requests so the caller can send error responses
/// back to the agents that made them.
pub fn handle_server_disconnect(
    server_name: &str,
    routing_table: &mut RoutingTable,
    id_map: &mut IdMap,
    sessions: &mut HashMap<String, ServerSession>,
) -> Vec<(RequestId, PendingRequest)> {
    routing_table.remove_server(server_name);

    if let Some(session) = sessions.get_mut(server_name) {
        session.mark_disconnected();
    }

    id_map.remove_by_server(server_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_disconnect_cleans_up() {
        let mut routing_table = RoutingTable::new("/".into());
        let mut id_map = IdMap::new();
        let mut sessions = HashMap::new();

        // Register a server with some tools.
        routing_table.register_tools(
            "test-server",
            vec![
                serde_json::json!({"name": "tool_a"}),
                serde_json::json!({"name": "tool_b"}),
            ],
        );
        sessions.insert(
            "test-server".into(),
            ServerSession::new(
                "test-server".into(),
                "/tmp/test.sock".into(),
                serde_json::json!({}),
                serde_json::json!({}),
                2,
                true,
            ),
        );

        // Add some pending requests for this server.
        id_map.insert(
            Some(1),
            RequestId::Number(10),
            "test-server".into(),
            "tools/call".into(),
        );
        id_map.insert(
            Some(2),
            RequestId::Number(20),
            "test-server".into(),
            "tools/call".into(),
        );
        // A request for a different server should NOT be removed.
        id_map.insert(
            Some(1),
            RequestId::Number(30),
            "other-server".into(),
            "tools/call".into(),
        );

        let orphaned = handle_server_disconnect(
            "test-server",
            &mut routing_table,
            &mut id_map,
            &mut sessions,
        );

        assert_eq!(orphaned.len(), 2);
        assert!(routing_table.resolve_tool("tool_a").is_none());
        assert_eq!(
            sessions["test-server"].state,
            crate::sessions::server_session::ServerState::Disconnected
        );
        assert_eq!(id_map.pending_count(), 1); // only other-server remains
    }
}
