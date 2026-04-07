use anyhow::{bail, Context, Result};
use serde_json::Value;
use tracing::{debug, info};

use crate::jsonrpc::types::{Message, Notification, Request, RequestId, Response};
use crate::socket::stream::{FramedReader, FramedWriter};

use super::capabilities;
use super::protocol;

/// Perform the MCP handshake as a **server** (kernel <- agent).
///
/// Expects the agent to send `initialize`, replies with capabilities,
/// then waits for the `notifications/initialized` notification.
///
/// When `instructions` is `Some`, includes the MCP `instructions` field in the
/// initialize result with structured namespace/tier metadata.
pub async fn handshake_as_server(
    reader: &mut FramedReader,
    writer: &mut FramedWriter,
    instructions: Option<&str>,
) -> Result<Value> {
    // 1. Read the agent's initialize request.
    let msg = reader
        .read_message()
        .await?
        .context("connection closed before initialize")?;

    let init_req = match msg {
        Message::Request(req) if req.method == protocol::METHOD_INITIALIZE => req,
        other => bail!("expected initialize request, got: {other:?}"),
    };

    let client_info = init_req
        .params
        .clone()
        .unwrap_or(Value::Object(Default::default()));

    debug!(
        client_info = %client_info,
        "received initialize from agent"
    );

    // 2. Send our initialize result (with instructions if provided).
    let result = match instructions {
        Some(text) => capabilities::initialize_result_with_instructions(text),
        None => capabilities::initialize_result(),
    };
    let response = Response::success(init_req.id, result);
    writer
        .write_message(&Message::Response(response))
        .await
        .context("failed to send initialize result")?;

    // 3. Wait for notifications/initialized.
    let msg = reader
        .read_message()
        .await?
        .context("connection closed before initialized notification")?;

    match msg {
        Message::Notification(n) if n.method == protocol::NOTIF_INITIALIZED => {
            info!("agent handshake complete");
        }
        other => bail!("expected initialized notification, got: {other:?}"),
    }

    Ok(client_info)
}

/// Perform the MCP handshake as a **client** (kernel -> server).
///
/// Sends `initialize` to the server, reads the result, then sends
/// `notifications/initialized`.
pub async fn handshake_as_client(
    reader: &mut FramedReader,
    writer: &mut FramedWriter,
    request_id: RequestId,
) -> Result<Value> {
    // 1. Send initialize request to the server.
    let params = capabilities::initialize_request();
    let req = Request::new(request_id.clone(), protocol::METHOD_INITIALIZE, Some(params));
    writer
        .write_message(&Message::Request(req))
        .await
        .context("failed to send initialize to server")?;

    // 2. Read the server's initialize result.
    let msg = reader
        .read_message()
        .await?
        .context("server closed connection before initialize response")?;

    let server_info = match msg {
        Message::Response(resp) if resp.id == request_id => {
            if let Some(err) = resp.error {
                bail!("server returned error on initialize: {} ({})", err.message, err.code);
            }
            resp.result
                .unwrap_or(Value::Object(Default::default()))
        }
        other => bail!("expected initialize response, got: {other:?}"),
    };

    debug!(server_info = %server_info, "received initialize result from server");

    // 3. Send notifications/initialized.
    let notif = Notification::new(protocol::NOTIF_INITIALIZED, None);
    writer
        .write_message(&Message::Notification(notif))
        .await
        .context("failed to send initialized notification")?;

    info!("server handshake complete");
    Ok(server_info)
}
