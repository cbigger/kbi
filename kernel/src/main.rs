mod boot;
mod config;
mod elicitation;
mod jsonrpc;
mod mcp;
mod notifications;
mod router;
mod sampling;
mod security;
mod sessions;
mod socket;
mod systemd;
mod tasks;

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::net::UnixStream;
use tokio::sync::Mutex;
use tracing::{error, info, warn};

use config::KernelConfig;
use jsonrpc::types::{Message, Request, RequestId, Response, RpcError};
use mcp::{capabilities, handshake, protocol};
use router::aggregator;
use router::dispatch::{self, DispatchAction};
use router::id_map::IdMap;
use router::meta_tools;
use router::table::RoutingTable;
use socket::stream::{FramedReader, FramedWriter};

/// Shared kernel state.
struct Kernel {
    config: KernelConfig,
    routing_table: RoutingTable,
    id_map: IdMap,
    /// Server name → write half of the connection to that server.
    server_writers: std::collections::HashMap<String, FramedWriter>,
}

#[tokio::main]
async fn main() -> Result<()> {
    // Initialize tracing.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    info!("kbi-kernel starting");

    // Load configuration.
    let config = match std::env::args().nth(1) {
        Some(path) => KernelConfig::load(Path::new(&path))
            .with_context(|| format!("loading config from {path}"))?,
        None => KernelConfig::load_or_default()?,
    };

    info!(
        agent_socket = %config.kernel.agent_socket,
        server_socket_dir = %config.kernel.server_socket_dir,
        "configuration loaded"
    );

    let routing_table = RoutingTable::new(config.routing.namespace_separator.clone());

    let kernel = Arc::new(Mutex::new(Kernel {
        config: config.clone(),
        routing_table,
        id_map: IdMap::new(),
        server_writers: std::collections::HashMap::new(),
    }));

    // Boot sequence: connect to each system server and perform MCP handshake.
    for server_name in &config.boot.servers {
        let socket_path = config.server_socket_path(server_name);
        info!(server = %server_name, path = %socket_path, "connecting to system server");

        match connect_and_handshake_server(&socket_path, server_name, Arc::clone(&kernel)).await {
            Ok(()) => info!(server = %server_name, "system server ready"),
            Err(e) => {
                error!(server = %server_name, error = %e, "failed to connect to system server");
                return Err(e).with_context(|| format!("boot failed: {server_name}"));
            }
        }
    }

    info!("boot sequence complete, all system servers connected");

    // Bind the agent listener socket.
    let listener = socket::listener::bind_agent_listener(&config.kernel.agent_socket).await?;

    info!("accepting agent connections");

    // Main accept loop.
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

/// Connect to a backend server, perform MCP handshake, and populate the routing table.
async fn connect_and_handshake_server(
    socket_path: &str,
    server_name: &str,
    kernel: Arc<Mutex<Kernel>>,
) -> Result<()> {
    let stream = socket::connector::connect_to_server(socket_path, 10).await?;
    let (read_half, write_half) = stream.into_split();
    let mut reader = FramedReader::new(read_half);
    let mut writer = FramedWriter::new(write_half);

    // MCP handshake as client.
    let request_id = {
        let k = kernel.lock().await;
        k.id_map.next_id()
    };
    let server_info =
        handshake::handshake_as_client(&mut reader, &mut writer, request_id).await?;

    info!(
        server = %server_name,
        info = %server_info,
        "handshake complete with server"
    );

    // Fetch the server's tool list.
    let tools_request_id = {
        let k = kernel.lock().await;
        k.id_map.next_id()
    };
    let tools_req = Request::new(
        tools_request_id.clone(),
        protocol::METHOD_TOOLS_LIST,
        Some(serde_json::json!({})),
    );
    writer
        .write_message(&Message::Request(tools_req))
        .await
        .context("failed to send tools/list")?;

    let tools_response = reader
        .read_message()
        .await?
        .context("server closed before tools/list response")?;

    let tools = match tools_response {
        Message::Response(resp) if resp.id == tools_request_id => {
            if let Some(err) = resp.error {
                warn!(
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
            warn!(server = %server_name, msg = ?other, "unexpected response to tools/list");
            vec![]
        }
    };

    info!(
        server = %server_name,
        tool_count = tools.len(),
        "registered server tools"
    );

    // Register in routing table and store the writer.
    {
        let mut k = kernel.lock().await;
        k.routing_table.register_tools(server_name, tools);
        k.server_writers.insert(server_name.to_string(), writer);
    }

    // Spawn a task to read messages from this server (responses, notifications).
    let kernel_clone = kernel;
    let name = server_name.to_string();
    tokio::spawn(async move {
        if let Err(e) = handle_server_messages(&name, reader, kernel_clone).await {
            warn!(server = %name, error = %e, "server reader task ended");
        }
    });

    Ok(())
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
                k.routing_table.remove_server(server_name);
                k.server_writers.remove(server_name);
                return Ok(());
            }
        };

        match msg {
            Message::Response(resp) => {
                // Look up the ID mapping and forward to the originating agent.
                let mut k = kernel.lock().await;
                if let Some(pending) = k.id_map.remove(&resp.id) {
                    let response = Response {
                        id: pending.original_id,
                        ..resp
                    };
                    // In Phase 1 we log; agent forwarding comes in Phase 4.
                    info!(
                        server = %server_name,
                        method = %pending.method,
                        agent_id = ?pending.agent_id,
                        "received response from server (agent forwarding not yet implemented)"
                    );
                    let _ = response; // Will be forwarded in Phase 4.
                } else {
                    warn!(
                        server = %server_name,
                        id = %resp.id,
                        "received response for unknown request ID"
                    );
                }
            }
            Message::Notification(notif) => {
                info!(
                    server = %server_name,
                    method = %notif.method,
                    "received notification from server (routing not yet implemented)"
                );
            }
            Message::Request(req) => {
                // Server→client requests (sampling, elicitation) — Phase 8+.
                info!(
                    server = %server_name,
                    method = %req.method,
                    "received server-to-client request (not yet implemented)"
                );
            }
        }
    }
}

/// Handle a single agent connection.
async fn handle_agent_connection(
    stream: tokio::net::UnixStream,
    kernel: Arc<Mutex<Kernel>>,
) -> Result<()> {
    let (read_half, write_half) = stream.into_split();
    let mut reader = FramedReader::new(read_half);
    let mut writer = FramedWriter::new(write_half);

    // Perform MCP handshake as server.
    let client_info = handshake::handshake_as_server(&mut reader, &mut writer).await?;
    info!(client_info = %client_info, "agent connected");

    // Main message loop for this agent.
    loop {
        let msg = match reader.read_message().await? {
            Some(msg) => msg,
            None => {
                info!("agent disconnected");
                return Ok(());
            }
        };

        match msg {
            Message::Request(request) => {
                handle_agent_request(request, &mut writer, &kernel).await?;
            }
            Message::Notification(notif) => {
                info!(method = %notif.method, "agent notification (routing not yet implemented)");
            }
            Message::Response(resp) => {
                // Agent responses to server-initiated requests (sampling) — Phase 8.
                info!(id = %resp.id, "agent response (sampling relay not yet implemented)");
            }
        }
    }
}

/// Dispatch a single agent request.
async fn handle_agent_request(
    request: Request,
    writer: &mut FramedWriter,
    kernel: &Arc<Mutex<Kernel>>,
) -> Result<()> {
    let action = {
        let k = kernel.lock().await;
        dispatch::dispatch_agent_request(request, &k.routing_table)
    };

    match action {
        DispatchAction::Initialize { request } => {
            // Agent already went through handshake; duplicate initialize is an error.
            let resp = Response::error(
                request.id,
                RpcError::invalid_request("already initialized"),
            );
            writer.write_message(&Message::Response(resp)).await?;
        }

        DispatchAction::Ping { request } => {
            let resp = Response::success(request.id, serde_json::json!({}));
            writer.write_message(&Message::Response(resp)).await?;
        }

        DispatchAction::AggregateToolsList { request } => {
            let k = kernel.lock().await;
            let mut result = aggregator::aggregate_tools(&k.routing_table);
            // Append meta-tool definitions.
            if let Some(tools) = result.get_mut("tools").and_then(|t| t.as_array_mut()) {
                tools.extend(meta_tools::meta_tool_definitions());
            }
            let resp = Response::success(request.id, result);
            drop(k);
            writer.write_message(&Message::Response(resp)).await?;
        }

        DispatchAction::AggregateResourcesList { request } => {
            let k = kernel.lock().await;
            let result = aggregator::aggregate_resources(&k.routing_table);
            let resp = Response::success(request.id, result);
            drop(k);
            writer.write_message(&Message::Response(resp)).await?;
        }

        DispatchAction::AggregatePromptsList { request } => {
            let k = kernel.lock().await;
            let result = aggregator::aggregate_prompts(&k.routing_table);
            let resp = Response::success(request.id, result);
            drop(k);
            writer.write_message(&Message::Response(resp)).await?;
        }

        DispatchAction::HandleMetaTool { tool_name, request } => {
            let k = kernel.lock().await;
            let resp = match tool_name.as_str() {
                dispatch::META_TOOL_LIST_NAMESPACE => {
                    meta_tools::handle_list_namespace_tools(&request, &k.routing_table)
                }
                dispatch::META_TOOL_READ_SKILL => {
                    // read_skill needs to forward resources/read to the server — Phase 4.
                    Response::error(
                        request.id,
                        RpcError::internal_error("read_skill not yet implemented"),
                    )
                }
                _ => Response::error(
                    request.id,
                    RpcError::method_not_found(format!("unknown meta-tool: {tool_name}")),
                ),
            };
            drop(k);
            writer.write_message(&Message::Response(resp)).await?;
        }

        DispatchAction::ForwardToServer { server, mut request } => {
            let mut k = kernel.lock().await;

            // Rewrite the request ID.
            let original_id = request.id.clone();
            let kernel_id = k.id_map.insert(
                None, // agent_id — will be populated in Phase 4
                original_id.clone(),
                server.clone(),
                request.method.clone(),
            );
            request.id = kernel_id.clone();

            // Forward to the server.
            match k.server_writers.get_mut(&server) {
                Some(server_writer) => {
                    if let Err(e) = server_writer.write_message(&Message::Request(request)).await {
                        // Remove the pending mapping on write failure.
                        warn!(server = %server, error = %e, "failed to forward request");
                        k.id_map.remove(&kernel_id);
                        let resp = Response::error(
                            original_id,
                            RpcError::internal_error(format!("server {server} unavailable")),
                        );
                        drop(k);
                        writer.write_message(&Message::Response(resp)).await?;
                    }
                    // Response will come back through handle_server_messages.
                    // In Phase 4, we'll store the agent writer for forwarding.
                }
                None => {
                    let resp = Response::error(
                        original_id,
                        RpcError::internal_error(format!("server {server} not connected")),
                    );
                    drop(k);
                    writer.write_message(&Message::Response(resp)).await?;
                }
            }
        }

        DispatchAction::Error { response } => {
            writer.write_message(&Message::Response(response)).await?;
        }
    }

    Ok(())
}
