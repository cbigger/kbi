use std::collections::HashMap;

use serde_json::{json, Value};
use tracing::{debug, info, warn};

use crate::jsonrpc::types::{Message, Notification, Request};
use crate::mcp::protocol;
use crate::old_router::id_map::IdMap;
use crate::old_router::table::RoutingTable;
use crate::sessions::{AgentSession, ServerSession};
use crate::socket::stream::FramedWriter;

/// Initiate a tools/list re-fetch from a server after receiving tools/list_changed.
///
/// Sends a `tools/list` request to the server using a kernel-internal ID (no agent).
/// The response will be handled by `handle_tools_list_response` when it arrives.
pub async fn initiate_tools_refetch(
    server_name: &str,
    id_map: &mut IdMap,
    server_writers: &mut HashMap<String, FramedWriter>,
) {
    let kernel_id = id_map.insert(
        None,                                        // kernel-internal request
        crate::jsonrpc::types::RequestId::Number(0), // placeholder original ID
        server_name.to_string(),
        protocol::METHOD_TOOLS_LIST.to_string(),
    );

    let request = Request {
        jsonrpc: "2.0".into(),
        id: kernel_id.clone(),
        method: protocol::METHOD_TOOLS_LIST.into(),
        params: Some(json!({})),
    };

    info!(server = %server_name, "re-fetching tools/list after list_changed");

    if let Some(writer) = server_writers.get_mut(server_name) {
        if let Err(e) = writer.write_message(&Message::Request(request)).await {
            warn!(
                server = %server_name,
                error = %e,
                "failed to send tools/list re-fetch"
            );
            id_map.remove(&kernel_id);
        }
    } else {
        warn!(server = %server_name, "server not connected for tools/list re-fetch");
        id_map.remove(&kernel_id);
    }
}

/// Handle the response to a kernel-initiated `tools/list` re-fetch.
///
/// Updates the routing table and fans out `notifications/tools/list_changed` to
/// all connected agents who have access to the server.
pub async fn handle_tools_list_response(
    server_name: &str,
    result: &Value,
    routing_table: &mut RoutingTable,
    server_sessions: &mut HashMap<String, ServerSession>,
    agent_sessions: &HashMap<u64, AgentSession>,
    agent_writers: &mut HashMap<u64, FramedWriter>,
) {
    // Parse tools from the response.
    let tools = match result.get("tools").and_then(|t| t.as_array()) {
        Some(tools) => tools.clone(),
        None => {
            warn!(server = %server_name, "tools/list response missing tools array");
            return;
        }
    };

    let tool_count = tools.len();
    info!(server = %server_name, tool_count = tool_count, "updating routing table from tools/list_changed");

    // Update routing table.
    routing_table.register_tools(server_name, tools);

    // Update server session tool count.
    if let Some(session) = server_sessions.get_mut(server_name) {
        session.tool_count = tool_count;
    }

    // Fan-out tools/list_changed to permitted agents.
    fan_out_list_changed(server_name, agent_sessions, agent_writers).await;
}

/// Send `notifications/tools/list_changed` to all agents with access to the server.
async fn fan_out_list_changed(
    server_name: &str,
    agent_sessions: &HashMap<u64, AgentSession>,
    agent_writers: &mut HashMap<u64, FramedWriter>,
) {
    let notif = Notification {
        jsonrpc: "2.0".into(),
        method: protocol::NOTIF_TOOLS_LIST_CHANGED.into(),
        params: None,
    };

    let mut notified = 0u32;

    for (agent_id, session) in agent_sessions {
        if !session.may_access_server(server_name) {
            continue;
        }

        if let Some(writer) = agent_writers.get_mut(agent_id) {
            if let Err(e) = writer
                .write_message(&Message::Notification(notif.clone()))
                .await
            {
                warn!(
                    agent_id = agent_id,
                    error = %e,
                    "failed to send tools/list_changed to agent"
                );
            } else {
                notified += 1;
            }
        }
    }

    debug!(
        server = %server_name,
        agents_notified = notified,
        "tools/list_changed fan-out complete"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn make_agent_session(agent_id: u64, servers: &[&str]) -> AgentSession {
        let permitted: HashSet<String> = servers.iter().map(|s| s.to_string()).collect();
        AgentSession::new(
            agent_id,
            crate::security::peercred::PeerCredentials {
                uid: 1000,
                gid: 1000,
                pid: 1,
            },
            Some("test-user".into()),
            permitted,
        )
    }

    #[test]
    fn fan_out_filters_by_permission() {
        // This is a logic test — we can't easily test async writer output,
        // but we verify the filtering logic by checking session permissions.
        let sessions: HashMap<u64, AgentSession> = [
            (1, make_agent_session(1, &["postgres", "registry"])),
            (2, make_agent_session(2, &["github"])),
            (3, make_agent_session(3, &["postgres"])),
        ]
        .into();

        // Agents 1 and 3 have access to "postgres", agent 2 does not.
        assert!(sessions[&1].may_access_server("postgres"));
        assert!(!sessions[&2].may_access_server("postgres"));
        assert!(sessions[&3].may_access_server("postgres"));
    }
}
