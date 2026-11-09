// Phase 0: much of the kernel is either used by Phase 1 (resources, prompts,
// capability structs, protocol constants) or replaced by it (the router task
// of ADR-0017). Dead-code warnings are suppressed until that restructuring;
// remove this attribute in Phase 1.
#![allow(dead_code)]

mod boot;
mod config;
mod elicitation;
mod jsonrpc;
mod mcp;
mod notifications;
mod old_router;
mod router;
mod sampling;
mod security;
mod sessions;
mod socket;
mod systemd;
mod tasks;

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::sync::Mutex;
use tracing::{debug, error, info, warn};

use boot::sequence::{SamplingProfile, TierConfig};
use config::KernelConfig;
use jsonrpc::types::{Message, Notification, Request, Response, RpcError};
use mcp::protocol;
use old_router::aggregator;
use old_router::dispatch::{self, DispatchAction};
use old_router::id_map::IdMap;
use old_router::meta_tools;
use old_router::table::RoutingTable;
use sampling::SamplingState;
use security::peercred;
use security::request_gate::{self, GateDecision};
use sessions::{AgentSession, ServerSession};
use socket::stream::{FramedReader, FramedWriter};

/// Shared kernel state.
pub(crate) struct Kernel {
    #[allow(dead_code)]
    config: KernelConfig,
    routing_table: RoutingTable,
    id_map: IdMap,
    /// Server name -> write half of the connection to that server.
    server_writers: HashMap<String, FramedWriter>,
    /// Server name -> session metadata (capabilities, health, tool count).
    server_sessions: HashMap<String, ServerSession>,
    /// Agent ID counter.
    next_agent_id: AtomicU64,
    /// Agent ID -> write half for forwarding responses.
    agent_writers: HashMap<u64, FramedWriter>,
    /// Agent ID -> session state (identity, permissions).
    agent_sessions: HashMap<u64, AgentSession>,
    /// D-Bus client for systemd integration (None when D-Bus is unavailable).
    #[allow(dead_code)]
    systemd_client: Option<systemd::SystemdClient>,
    /// Sampling profiles loaded at boot, keyed by server name.
    sampling_profiles: HashMap<String, SamplingProfile>,
    /// Sampling relay state: budgets and in-flight calls.
    sampling_state: SamplingState,
    /// Tier config loaded at boot.
    tier_config: Option<TierConfig>,
    /// Resource subscription tracking: URI → set of subscribed agent IDs.
    resource_subscriptions: notifications::resources::SubscriptionMap,
}

#[tokio::main]
async fn main() -> Result<()> {
    // Load configuration first (errors go to stderr naturally).
    let config_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| config::DEFAULT_PATH.to_string());
    let (config, config_warnings) = KernelConfig::load(Path::new(&config_path))
        .with_context(|| format!("loading config from {config_path}"))?;

    // Initialize tracing with journald support when running under systemd.
    systemd::journal::init_logging(&config.kernel.log_level);

    info!("kbi-kernel starting");
    for w in &config_warnings {
        warn!(config = %config_path, "{w}");
    }
    info!(config = %config_path, "configuration loaded");

    // Notify systemd: not ready yet (boot sequence step 4).
    systemd::notify::notify_booting();

    let routing_table = RoutingTable::new(config.separator().to_string());
    let id_map = IdMap::new();

    // Boot sequence: connect to each system server and perform MCP handshake.
    // Populates routing table from tools/list responses (steps 5-9).
    let mut rt = routing_table;
    let boot_result = boot::run_boot_sequence(&config, &mut rt, &id_map).await?;

    let sampling_state = SamplingState::new(
        config.sampling.default_budget_per_agent,
        config.sampling.default_budget_per_server,
    );

    let kernel = Arc::new(Mutex::new(Kernel {
        config: config.clone(),
        routing_table: rt,
        id_map,
        server_writers: boot_result.writers,
        server_sessions: boot_result.sessions,
        next_agent_id: AtomicU64::new(1),
        agent_writers: HashMap::new(),
        agent_sessions: HashMap::new(),
        systemd_client: None,
        sampling_profiles: HashMap::new(),
        sampling_state,
        tier_config: None,
        resource_subscriptions: HashMap::new(),
    }));

    // Spawn reader tasks for each system server.
    for (name, reader) in boot_result.readers {
        let kernel_clone = Arc::clone(&kernel);
        let server_name = name.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_server_messages(&server_name, reader, kernel_clone).await {
                warn!(server = %server_name, error = %e, "server reader task ended");
            }
        });
    }

    // Load sampling profiles (arch doc step 10) and index them by server name.
    let sampling_profiles: HashMap<String, SamplingProfile> =
        boot::load_sampling_profiles(&config.paths.sampling_profiles)
            .into_iter()
            .map(|p| (p.server.clone(), p))
            .collect();

    // Load tier config (arch doc step 11).
    let tier_config = boot::load_tier_config(&config.paths.tiers);

    // Store loaded configs in kernel state.
    {
        let mut k = kernel.lock().await;
        k.sampling_profiles = sampling_profiles;
        k.tier_config = tier_config;
    }

    // Connect to D-Bus for systemd integration (graceful failure).
    let systemd_client = match systemd::SystemdClient::connect("kbi-mcp-").await {
        Ok(client) => {
            // Subscribe to Manager signals so we can receive unit events.
            if let Err(e) = client.subscribe().await {
                warn!(error = %e, "failed to subscribe to systemd signals");
            }

            // Subscribe to unit state change events (boot sequence step 12).
            match systemd::events::subscribe_unit_changes(client.connection(), client.unit_prefix())
                .await
            {
                Ok(mut events_rx) => {
                    // Spawn a task to log unit state changes.
                    // Phase 3+ will add real handling (reconnection, routing table updates).
                    tokio::spawn(async move {
                        while let Some(event) = events_rx.recv().await {
                            info!(
                                unit = %event.unit_name,
                                active = %event.active_state,
                                sub = %event.sub_state,
                                "systemd unit state changed"
                            );
                        }
                    });
                }
                Err(e) => {
                    warn!(error = %e, "failed to subscribe to unit state changes");
                }
            }

            Some(client)
        }
        Err(e) => {
            warn!(error = %e, "D-Bus unavailable — running without systemd integration");
            None
        }
    };

    // Store D-Bus client in kernel state.
    {
        let mut k = kernel.lock().await;
        k.systemd_client = systemd_client;
    }

    // Spawn watchdog task (no-op if not running under systemd).
    let _watchdog_handle = systemd::notify::spawn_watchdog_task();

    // Notify systemd: ready to accept connections (boot sequence step 13).
    systemd::notify::notify_ready();

    // Bind the agent listener socket (with socket activation support).
    let listener = socket::listener::bind_agent_listener(kbi_names::derived::KERNEL_SOCKET).await?;

    info!("accepting agent connections");

    // Main accept loop (boot sequence step 14).
    loop {
        match listener.accept().await {
            Ok((stream, _addr)) => {
                let kernel = Arc::clone(&kernel);
                tokio::spawn(async move {
                    if let Err(e) = handle_agent_connection(stream, kernel).await {
                        warn!(error = %e, "agent connection ended with error");
                    }
                });
            }
            Err(e) => {
                error!(error = %e, "failed to accept agent connection");
            }
        }
    }
}

/// Read loop for messages coming from a backend server.
async fn handle_server_messages(
    server_name: &str,
    mut reader: FramedReader,
    kernel: Arc<Mutex<Kernel>>,
) -> Result<()> {
    loop {
        let msg = match reader.read_message().await? {
            Some(msg) => msg,
            None => {
                info!(server = %server_name, "server connection closed");
                let mut k = kernel.lock().await;
                let k = &mut *k; // reborrow to allow disjoint field access
                let orphaned = sessions::lifecycle::handle_server_disconnect(
                    server_name,
                    &mut k.routing_table,
                    &mut k.id_map,
                    &mut k.server_sessions,
                );
                k.server_writers.remove(server_name);

                // Send error responses to agents with orphaned requests.
                for (_, pending) in orphaned {
                    if let Some(agent_id) = pending.agent_id {
                        if let Some(writer) = k.agent_writers.get_mut(&agent_id) {
                            let resp = Response::error(
                                pending.original_id,
                                RpcError::internal_error(format!(
                                    "server {server_name} disconnected"
                                )),
                            );
                            if let Err(e) = writer.write_message(&Message::Response(resp)).await {
                                warn!(
                                    agent_id = agent_id,
                                    error = %e,
                                    "failed to send disconnect error to agent"
                                );
                            }
                        }
                    }
                }

                return Ok(());
            }
        };

        match msg {
            Message::Response(resp) => {
                let mut k = kernel.lock().await;
                let Some(resp_id) = resp.id.clone() else {
                    warn!(server = %server_name, "dropping null-id response from server");
                    continue;
                };
                if let Some(pending) = k.id_map.remove(&resp_id) {
                    match pending.agent_id {
                        Some(agent_id) => {
                            let response = Response {
                                id: Some(pending.original_id),
                                ..resp
                            };
                            if let Some(writer) = k.agent_writers.get_mut(&agent_id) {
                                if let Err(e) =
                                    writer.write_message(&Message::Response(response)).await
                                {
                                    warn!(
                                        server = %server_name,
                                        agent_id = agent_id,
                                        error = %e,
                                        "failed to forward response to agent"
                                    );
                                }
                            } else {
                                warn!(
                                    server = %server_name,
                                    agent_id = agent_id,
                                    "agent disconnected before response arrived"
                                );
                            }
                        }
                        None => {
                            // Kernel-internal request (boot-time or re-fetch).
                            if pending.method == protocol::METHOD_TOOLS_LIST {
                                // This is a tools/list re-fetch triggered by list_changed.
                                if let Some(ref result) = resp.result {
                                    let k = &mut *k; // reborrow for disjoint access
                                    notifications::list_changed::handle_tools_list_response(
                                        server_name,
                                        result,
                                        &mut k.routing_table,
                                        &mut k.server_sessions,
                                        &k.agent_sessions,
                                        &mut k.agent_writers,
                                    )
                                    .await;
                                }
                            } else {
                                info!(
                                    server = %server_name,
                                    method = %pending.method,
                                    "received response for kernel-internal request"
                                );
                            }
                        }
                    }
                } else {
                    warn!(
                        server = %server_name,
                        id = %resp_id,
                        "received response for unknown request ID"
                    );
                }
            }
            Message::Notification(notif) => {
                handle_server_notification(&notif, server_name, &kernel).await;
            }
            Message::Request(req) => {
                handle_server_request(req, server_name, &kernel).await;
            }
        }
    }
}

/// Route a server→client request (sampling, elicitation, roots/list).
async fn handle_server_request(request: Request, server_name: &str, kernel: &Arc<Mutex<Kernel>>) {
    match request.method.as_str() {
        protocol::METHOD_SAMPLING_CREATE_MESSAGE => {
            sampling::relay::handle_sampling_request(request, server_name, kernel).await;
        }
        protocol::METHOD_ELICITATION_CREATE => {
            // Elicitation relay is Phase 10 — respond with method_not_found
            // so the server doesn't hang.
            debug!(
                server = %server_name,
                "elicitation/create not yet implemented (Phase 10)"
            );
            let response = Response::error(
                request.id,
                RpcError::method_not_found(protocol::METHOD_ELICITATION_CREATE),
            );
            let mut k = kernel.lock().await;
            if let Some(writer) = k.server_writers.get_mut(server_name) {
                let _ = writer.write_message(&Message::Response(response)).await;
            }
        }
        protocol::METHOD_ROOTS_LIST => {
            // Roots are not yet modeled in the kernel — respond with an
            // empty list so the server gets a valid answer.
            debug!(server = %server_name, "roots/list responding empty");
            let response = Response::success(request.id, serde_json::json!({ "roots": [] }));
            let mut k = kernel.lock().await;
            if let Some(writer) = k.server_writers.get_mut(server_name) {
                let _ = writer.write_message(&Message::Response(response)).await;
            }
        }
        other => {
            warn!(
                server = %server_name,
                method = %other,
                "unexpected server→client request method"
            );
            let response =
                Response::error(request.id, RpcError::method_not_found(other.to_string()));
            let mut k = kernel.lock().await;
            if let Some(writer) = k.server_writers.get_mut(server_name) {
                let _ = writer.write_message(&Message::Response(response)).await;
            }
        }
    }
}

/// Route a notification received from a backend server.
async fn handle_server_notification(
    notif: &Notification,
    server_name: &str,
    kernel: &Arc<Mutex<Kernel>>,
) {
    match notif.method.as_str() {
        protocol::NOTIF_TOOLS_LIST_CHANGED => {
            let mut k = kernel.lock().await;
            let k = &mut *k;
            notifications::list_changed::initiate_tools_refetch(
                server_name,
                &mut k.id_map,
                &mut k.server_writers,
            )
            .await;
        }
        protocol::NOTIF_RESOURCES_UPDATED => {
            let mut k = kernel.lock().await;
            let k = &mut *k;
            notifications::resources::handle_resources_updated(
                notif,
                server_name,
                &k.resource_subscriptions,
                &mut k.agent_writers,
            )
            .await;
        }
        protocol::NOTIF_PROGRESS => {
            let mut k = kernel.lock().await;
            let k = &mut *k;
            notifications::progress::handle_server_progress(
                notif,
                server_name,
                &k.id_map,
                &mut k.agent_writers,
            )
            .await;
        }
        protocol::NOTIF_LOGGING_MESSAGE => {
            notifications::logging::handle_server_logging(notif, server_name);
        }
        protocol::NOTIF_RESOURCES_LIST_CHANGED | protocol::NOTIF_PROMPTS_LIST_CHANGED => {
            // TODO: Similar to tools/list_changed — re-fetch and fan-out.
            // For now, just log. Full implementation is low priority since
            // resources/prompts list changes are rare for system servers.
            info!(
                server = %server_name,
                method = %notif.method,
                "received list_changed notification (re-fetch not yet implemented)"
            );
        }
        other => {
            debug!(
                server = %server_name,
                method = %other,
                "ignoring unknown server notification"
            );
        }
    }
}

/// Handle a single agent connection.
async fn handle_agent_connection(
    stream: tokio::net::UnixStream,
    kernel: Arc<Mutex<Kernel>>,
) -> Result<()> {
    // 1. Extract peer credentials before splitting the stream.
    let creds = peercred::extract(&stream).context("failed to extract peer credentials")?;

    info!(
        uid = creds.uid,
        gid = creds.gid,
        pid = creds.pid,
        "agent connection: peer credentials extracted"
    );

    // 2. Split stream for bidirectional I/O.
    let (read_half, write_half) = stream.into_split();
    let mut reader = FramedReader::new(read_half);
    let mut writer = FramedWriter::new(write_half);

    // 3. Resolve username from uid.
    let username = peercred::resolve_username(creds.uid);
    if let Some(ref name) = username {
        info!(uid = creds.uid, username = %name, "resolved agent username");
    }

    // 4. Resolve permitted servers and generate instructions.
    let (instructions, permitted_servers) = {
        let k = kernel.lock().await;
        let server_names: Vec<&str> = k.server_sessions.keys().map(|s| s.as_str()).collect();

        // Resolve which servers this agent can access via Unix group membership.
        let mut permitted = match &username {
            Some(name) => peercred::resolve_permitted_servers(name, creds.gid, &server_names),
            None => std::collections::HashSet::new(),
        };

        // Dev-mode escape hatch: if the connecting uid matches the kernel's own uid,
        // grant access to all servers. This allows local development without kbi-server-* groups.
        let kernel_uid = unsafe { libc::getuid() };
        if creds.uid == kernel_uid && permitted.is_empty() {
            warn!(
                uid = creds.uid,
                "dev mode: agent has same uid as kernel, granting access to all servers"
            );
            for name in &server_names {
                permitted.insert(name.to_string());
            }
        }

        info!(
            uid = creds.uid,
            username = username.as_deref().unwrap_or("?"),
            permitted_count = permitted.len(),
            "agent permissions resolved"
        );

        // Generate the instructions metadata for the initialize response.
        let instructions = mcp::capabilities::generate_instructions(
            &k.routing_table,
            k.tier_config.as_ref(),
            username.as_deref(),
            &permitted,
        );

        (instructions, permitted)
    };

    // 5. Perform MCP handshake with instructions.
    let client_info =
        mcp::handshake::handshake_as_server(&mut reader, &mut writer, Some(&instructions)).await?;

    // 6. Assign agent ID and store session state.
    let agent_id = {
        let k = kernel.lock().await;
        k.next_agent_id.fetch_add(1, Ordering::Relaxed)
    };

    let session = AgentSession::new(agent_id, creds, username, permitted_servers)
        .with_capabilities(
            client_info.supports_sampling,
            client_info.supports_elicitation,
        );
    info!(
        agent_id = agent_id,
        client_info = %client_info,
        session = %session,
        "agent connected"
    );

    {
        let mut k = kernel.lock().await;
        k.agent_sessions.insert(agent_id, session);
        k.agent_writers.insert(agent_id, writer);
    }

    // 7. Enter the read loop.
    let result = agent_read_loop(&mut reader, agent_id, &kernel).await;

    // 8. Clean up on disconnect.
    {
        let mut k = kernel.lock().await;
        k.agent_writers.remove(&agent_id);
        k.agent_sessions.remove(&agent_id);
        let orphaned = k.id_map.remove_by_agent(agent_id);
        if !orphaned.is_empty() {
            warn!(
                agent_id = agent_id,
                orphaned_requests = orphaned.len(),
                "agent disconnected with pending requests"
            );
        }
        // Clean up resource subscriptions for this agent.
        notifications::resources::cleanup_agent_subscriptions(
            agent_id,
            &mut k.resource_subscriptions,
        );
        // Clean up sampling budgets and in-flight entries for this agent.
        k.sampling_state.cleanup_agent(agent_id);
    }

    info!(agent_id = agent_id, "agent disconnected");
    result
}

/// Read messages from an agent and dispatch them.
async fn agent_read_loop(
    reader: &mut FramedReader,
    agent_id: u64,
    kernel: &Arc<Mutex<Kernel>>,
) -> Result<()> {
    loop {
        let msg = match reader.read_message().await? {
            Some(msg) => msg,
            None => return Ok(()),
        };

        match msg {
            Message::Request(request) => {
                handle_agent_request(request, agent_id, kernel).await?;
            }
            Message::Notification(notif) => {
                handle_agent_notification(&notif, agent_id, kernel).await;
            }
            Message::Response(resp) => {
                sampling::relay::handle_sampling_response(resp, agent_id, kernel).await;
            }
        }
    }
}

/// Route a notification received from an agent.
async fn handle_agent_notification(
    notif: &Notification,
    agent_id: u64,
    kernel: &Arc<Mutex<Kernel>>,
) {
    match notif.method.as_str() {
        protocol::NOTIF_CANCELLED => {
            let mut k = kernel.lock().await;
            let k = &mut *k;
            notifications::cancelled::handle_agent_cancelled(
                notif,
                agent_id,
                &k.id_map,
                &mut k.server_writers,
            )
            .await;
        }
        protocol::NOTIF_ROOTS_LIST_CHANGED => {
            // Forward to servers that declared interest.
            // For now, just log. Full forwarding requires tracking which servers
            // have roots capability — this is a future enhancement.
            debug!(
                agent_id = agent_id,
                "received roots/list_changed from agent"
            );
        }
        other => {
            debug!(
                agent_id = agent_id,
                method = %other,
                "ignoring unknown agent notification"
            );
        }
    }
}

/// Write a response to an agent by ID (acquires kernel lock).
async fn write_to_agent(
    kernel: &Arc<Mutex<Kernel>>,
    agent_id: u64,
    response: Response,
) -> Result<()> {
    let mut k = kernel.lock().await;
    if let Some(writer) = k.agent_writers.get_mut(&agent_id) {
        writer.write_message(&Message::Response(response)).await?;
    } else {
        warn!(
            agent_id = agent_id,
            "agent gone before response could be sent"
        );
    }
    Ok(())
}

/// Dispatch a single agent request.
async fn handle_agent_request(
    request: Request,
    agent_id: u64,
    kernel: &Arc<Mutex<Kernel>>,
) -> Result<()> {
    let action = {
        let k = kernel.lock().await;
        dispatch::dispatch_agent_request(request, &k.routing_table)
    };

    match action {
        DispatchAction::Initialize { request } => {
            let resp =
                Response::error(request.id, RpcError::invalid_request("already initialized"));
            write_to_agent(kernel, agent_id, resp).await?;
        }

        DispatchAction::Ping { request } => {
            let resp = Response::success(request.id, serde_json::json!({}));
            write_to_agent(kernel, agent_id, resp).await?;
        }

        DispatchAction::AggregateToolsList { request } => {
            let k = kernel.lock().await;

            // Get the agent's session for tier-filtered aggregation.
            let result = match k.agent_sessions.get(&agent_id) {
                Some(session) => {
                    let mut result = aggregator::aggregate_tools_for_agent(
                        &k.routing_table,
                        k.tier_config.as_ref(),
                        session.username.as_deref(),
                        &session.permitted_servers,
                    );
                    // Append meta-tool definitions (always visible).
                    if let Some(tools) = result.get_mut("tools").and_then(|t| t.as_array_mut()) {
                        tools.extend(meta_tools::meta_tool_definitions());
                    }
                    result
                }
                None => {
                    // No session (shouldn't happen) — fall back to full list.
                    let mut result = aggregator::aggregate_tools(&k.routing_table);
                    if let Some(tools) = result.get_mut("tools").and_then(|t| t.as_array_mut()) {
                        tools.extend(meta_tools::meta_tool_definitions());
                    }
                    result
                }
            };

            let resp = Response::success(request.id, result);
            drop(k);
            write_to_agent(kernel, agent_id, resp).await?;
        }

        DispatchAction::AggregateResourcesList { request } => {
            let k = kernel.lock().await;

            let result = match k.agent_sessions.get(&agent_id) {
                Some(session) => aggregator::aggregate_resources_for_agent(
                    &k.routing_table,
                    &session.permitted_servers,
                    false,
                ),
                None => aggregator::aggregate_resources(&k.routing_table),
            };

            let resp = Response::success(request.id, result);
            drop(k);
            write_to_agent(kernel, agent_id, resp).await?;
        }

        DispatchAction::AggregatePromptsList { request } => {
            let k = kernel.lock().await;

            let result = match k.agent_sessions.get(&agent_id) {
                Some(session) => aggregator::aggregate_prompts_for_agent(
                    &k.routing_table,
                    &session.permitted_servers,
                    false,
                ),
                None => aggregator::aggregate_prompts(&k.routing_table),
            };

            let resp = Response::success(request.id, result);
            drop(k);
            write_to_agent(kernel, agent_id, resp).await?;
        }

        DispatchAction::HandleMetaTool { tool_name, request } => {
            match tool_name.as_str() {
                dispatch::META_TOOL_LIST_NAMESPACE => {
                    let k = kernel.lock().await;

                    // Check the agent has access to the requested namespace.
                    let namespace = request
                        .params
                        .as_ref()
                        .and_then(|p| p.get("arguments"))
                        .and_then(|a| a.get("namespace"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");

                    if let Some(session) = k.agent_sessions.get(&agent_id) {
                        if !namespace.is_empty() && !session.may_access_server(namespace) {
                            let resp = Response::error(
                                request.id.clone(),
                                RpcError::invalid_params(format!(
                                    "access denied to namespace '{namespace}'"
                                )),
                            );
                            drop(k);
                            write_to_agent(kernel, agent_id, resp).await?;
                            return Ok(());
                        }
                    }

                    let resp = meta_tools::handle_list_namespace_tools(&request, &k.routing_table);
                    drop(k);
                    write_to_agent(kernel, agent_id, resp).await?;
                }

                dispatch::META_TOOL_READ_SKILL => {
                    // read_skill forwards a resources/read to the target server.
                    let mut k = kernel.lock().await;

                    // Check permission first.
                    let namespace = request
                        .params
                        .as_ref()
                        .and_then(|p| p.get("arguments"))
                        .and_then(|a| a.get("namespace"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");

                    if let Some(session) = k.agent_sessions.get(&agent_id) {
                        if !namespace.is_empty() && !session.may_access_server(namespace) {
                            let resp = Response::error(
                                request.id.clone(),
                                RpcError::invalid_params(format!(
                                    "access denied to namespace '{namespace}'"
                                )),
                            );
                            drop(k);
                            write_to_agent(kernel, agent_id, resp).await?;
                            return Ok(());
                        }
                    }

                    // Build the forwarding request with a kernel-assigned ID.
                    let original_id = request.id.clone();
                    let kernel_id = k.id_map.insert(
                        Some(agent_id),
                        original_id.clone(),
                        namespace.to_string(),
                        "resources/read".to_string(),
                    );

                    match meta_tools::build_read_skill_request(
                        &request,
                        &k.routing_table,
                        kernel_id.clone(),
                    ) {
                        Ok((server, forwarded_request)) => {
                            match k.server_writers.get_mut(&server) {
                                Some(server_writer) => {
                                    if let Err(e) = server_writer
                                        .write_message(&Message::Request(forwarded_request))
                                        .await
                                    {
                                        warn!(server = %server, error = %e, "failed to forward read_skill");
                                        k.id_map.remove(&kernel_id);
                                        let resp = Response::error(
                                            original_id,
                                            RpcError::internal_error(format!(
                                                "server {server} unavailable"
                                            )),
                                        );
                                        if let Some(writer) = k.agent_writers.get_mut(&agent_id) {
                                            let _ = writer
                                                .write_message(&Message::Response(resp))
                                                .await;
                                        }
                                    }
                                }
                                None => {
                                    k.id_map.remove(&kernel_id);
                                    let resp = Response::error(
                                        original_id,
                                        RpcError::internal_error(format!(
                                            "server {namespace} not connected"
                                        )),
                                    );
                                    if let Some(writer) = k.agent_writers.get_mut(&agent_id) {
                                        let _ =
                                            writer.write_message(&Message::Response(resp)).await;
                                    }
                                }
                            }
                        }
                        Err(err_resp) => {
                            k.id_map.remove(&kernel_id);
                            drop(k);
                            write_to_agent(kernel, agent_id, err_resp).await?;
                        }
                    }
                }

                _ => {
                    let resp = Response::error(
                        request.id,
                        RpcError::method_not_found(format!("unknown meta-tool: {tool_name}")),
                    );
                    write_to_agent(kernel, agent_id, resp).await?;
                }
            }
        }

        DispatchAction::ForwardToServer {
            server,
            mut request,
        } => {
            let mut k = kernel.lock().await;

            // Request gate: check that the agent is permitted to access this server.
            if let Some(session) = k.agent_sessions.get(&agent_id) {
                if let GateDecision::Deny { reason } = request_gate::check_request(session, &server)
                {
                    warn!(
                        agent_id = agent_id,
                        server = %server,
                        reason = %reason,
                        "request denied by gate"
                    );
                    let resp = Response::error(request.id, RpcError::invalid_request(reason));
                    if let Some(writer) = k.agent_writers.get_mut(&agent_id) {
                        let _ = writer.write_message(&Message::Response(resp)).await;
                    }
                    return Ok(());
                }
            }

            // Record resource subscriptions before forwarding.
            if request.method == protocol::METHOD_RESOURCES_SUBSCRIBE {
                if let Some(uri) = request
                    .params
                    .as_ref()
                    .and_then(|p| p.get("uri"))
                    .and_then(|v| v.as_str())
                {
                    notifications::resources::record_subscription(
                        uri,
                        agent_id,
                        &mut k.resource_subscriptions,
                    );
                }
            } else if request.method == protocol::METHOD_RESOURCES_UNSUBSCRIBE {
                if let Some(uri) = request
                    .params
                    .as_ref()
                    .and_then(|p| p.get("uri"))
                    .and_then(|v| v.as_str())
                {
                    notifications::resources::record_unsubscription(
                        uri,
                        agent_id,
                        &mut k.resource_subscriptions,
                    );
                }
            }

            // Extract progress token if present, rewrite with kernel token.
            let agent_progress_token = request
                .params
                .as_ref()
                .and_then(|p| p.get("_meta"))
                .and_then(|m| m.get("progressToken"))
                .cloned();

            let original_id = request.id.clone();
            let (kernel_id, kernel_progress_token) = k.id_map.insert_with_progress(
                Some(agent_id),
                original_id.clone(),
                server.clone(),
                request.method.clone(),
                agent_progress_token,
            );
            request.id = kernel_id.clone();

            // For tools/call, record the bare tool name so the sampling
            // pipeline can later look up which tool sponsors a backend's
            // sampling/createMessage request. Dispatch has already stripped
            // the namespace by this point, so params.name is the bare name.
            if request.method == protocol::METHOD_TOOLS_CALL {
                if let Some(tool_name) = request
                    .params
                    .as_ref()
                    .and_then(|p| p.get("name"))
                    .and_then(|v| v.as_str())
                {
                    k.id_map
                        .set_originating_tool(&kernel_id, tool_name.to_string());
                }
            }

            // If we generated a kernel progress token, rewrite it in the request params.
            if let Some(ref kpt) = kernel_progress_token {
                if let Some(params) = request.params.as_mut() {
                    if let Some(meta) = params.get_mut("_meta") {
                        if let Some(obj) = meta.as_object_mut() {
                            obj.insert("progressToken".into(), serde_json::json!(kpt));
                        }
                    }
                }
            }

            match k.server_writers.get_mut(&server) {
                Some(server_writer) => {
                    if let Err(e) = server_writer
                        .write_message(&Message::Request(request))
                        .await
                    {
                        warn!(server = %server, error = %e, "failed to forward request");
                        k.id_map.remove(&kernel_id);
                        let resp = Response::error(
                            original_id,
                            RpcError::internal_error(format!("server {server} unavailable")),
                        );
                        if let Some(writer) = k.agent_writers.get_mut(&agent_id) {
                            let _ = writer.write_message(&Message::Response(resp)).await;
                        }
                    }
                }
                None => {
                    k.id_map.remove(&kernel_id);
                    let resp = Response::error(
                        original_id,
                        RpcError::internal_error(format!("server {server} not connected")),
                    );
                    if let Some(writer) = k.agent_writers.get_mut(&agent_id) {
                        let _ = writer.write_message(&Message::Response(resp)).await;
                    }
                }
            }
        }

        DispatchAction::Error { response } => {
            write_to_agent(kernel, agent_id, response).await?;
        }
    }

    Ok(())
}
