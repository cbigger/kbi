use std::collections::HashMap;

use anyhow::{Context, Result};
use tokio::sync::mpsc;
use tracing::{debug, trace, warn};
use zbus::message::Type as MessageType;
use zbus::zvariant::OwnedValue;
use zbus::{Connection, MatchRule, MessageStream};

/// A unit state change event from systemd.
#[derive(Debug, Clone)]
pub struct UnitStateEvent {
    /// The unit name (e.g., "kbi-mcp-postgres.service").
    pub unit_name: String,
    /// The ActiveState ("active", "inactive", "failed", "activating", etc).
    pub active_state: String,
    /// The SubState ("running", "dead", "exited", etc).
    pub sub_state: String,
}

/// Subscribe to systemd unit state changes and return a receiver channel.
///
/// Spawns a background task that listens for `PropertiesChanged` signals on
/// `org.freedesktop.systemd1.Unit` interfaces and filters for KBI units
/// (matching the given prefix). Events are sent to the returned channel.
///
/// The `SystemdClient::subscribe()` method must be called first.
pub async fn subscribe_unit_changes(
    connection: &Connection,
    unit_prefix: &str,
) -> Result<mpsc::Receiver<UnitStateEvent>> {
    let rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .sender("org.freedesktop.systemd1")?
        .interface("org.freedesktop.DBus.Properties")?
        .member("PropertiesChanged")?
        .build();

    let stream = MessageStream::for_match_rule(rule, connection, Some(64))
        .await
        .context("failed to create message stream for PropertiesChanged")?;

    let (tx, rx) = mpsc::channel(64);
    let prefix = unit_prefix.to_string();

    tokio::spawn(async move {
        if let Err(e) = run_event_loop(stream, &prefix, tx).await {
            warn!(error = %e, "systemd event listener stopped");
        }
    });

    debug!("subscribed to systemd unit state changes");
    Ok(rx)
}

async fn run_event_loop(
    mut stream: MessageStream,
    unit_prefix: &str,
    tx: mpsc::Sender<UnitStateEvent>,
) -> Result<()> {
    use futures_lite::StreamExt;

    while let Some(msg) = stream.next().await {
        let msg = match msg {
            Ok(m) => m,
            Err(e) => {
                warn!(error = %e, "error receiving D-Bus message");
                continue;
            }
        };

        if let Some(event) = parse_properties_changed(&msg, unit_prefix) {
            debug!(
                unit = %event.unit_name,
                active = %event.active_state,
                sub = %event.sub_state,
                "unit state changed"
            );
            if tx.send(event).await.is_err() {
                // Receiver dropped — stop listening.
                break;
            }
        }
    }
    Ok(())
}

/// Parse a PropertiesChanged signal into a UnitStateEvent, if relevant.
///
/// Returns None if:
/// - The signal is not from a KBI unit
/// - The changed properties don't include ActiveState or SubState
fn parse_properties_changed(
    msg: &zbus::message::Message,
    unit_prefix: &str,
) -> Option<UnitStateEvent> {
    // Extract the object path — it encodes the unit name.
    let header = msg.header();
    let path = header.path()?.as_str();

    // systemd unit paths look like: /org/freedesktop/systemd1/unit/kbi_2dmcp_2dpostgres_2eservice
    if !path.starts_with("/org/freedesktop/systemd1/unit/") {
        return None;
    }

    let encoded_name = path.strip_prefix("/org/freedesktop/systemd1/unit/")?;
    let unit_name = decode_unit_name(encoded_name);

    // Filter for KBI units.
    if !unit_name.starts_with(unit_prefix) && !unit_name.starts_with("kbi-") {
        trace!(unit = %unit_name, "ignoring non-KBI unit event");
        return None;
    }

    // Parse the signal body: (interface_name, changed_properties, invalidated_properties)
    let body = msg.body();
    let (_iface, changed, _invalidated): (
        String,
        HashMap<String, OwnedValue>,
        Vec<String>,
    ) = body.deserialize().ok()?;

    let active_state = changed
        .get("ActiveState")
        .and_then(|v| <String>::try_from(v.clone()).ok())
        .unwrap_or_default();

    let sub_state = changed
        .get("SubState")
        .and_then(|v| <String>::try_from(v.clone()).ok())
        .unwrap_or_default();

    // Only emit if we have at least one state field.
    if active_state.is_empty() && sub_state.is_empty() {
        return None;
    }

    Some(UnitStateEvent {
        unit_name,
        active_state,
        sub_state,
    })
}

/// Decode a systemd unit name from its D-Bus object path encoding.
///
/// systemd escapes unit names: '-' → '_2d', '.' → '_2e', etc.
fn decode_unit_name(encoded: &str) -> String {
    let mut result = String::with_capacity(encoded.len());
    let mut chars = encoded.chars();

    while let Some(c) = chars.next() {
        if c == '_' {
            // Read two hex digits.
            let hex: String = chars.by_ref().take(2).collect();
            if hex.len() == 2 {
                if let Ok(byte) = u8::from_str_radix(&hex, 16) {
                    result.push(byte as char);
                    continue;
                }
            }
            // Malformed escape — output as-is.
            result.push('_');
            result.push_str(&hex);
        } else {
            result.push(c);
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_unit_name_basic() {
        assert_eq!(
            decode_unit_name("kbi_2dmcp_2dpostgres_2eservice"),
            "kbi-mcp-postgres.service"
        );
    }

    #[test]
    fn decode_unit_name_no_escapes() {
        assert_eq!(decode_unit_name("simple"), "simple");
    }

    #[test]
    fn decode_unit_name_kernel() {
        assert_eq!(
            decode_unit_name("kbi_2dkernel_2eservice"),
            "kbi-kernel.service"
        );
    }
}
