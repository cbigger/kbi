use std::collections::{HashMap, HashSet};

use serde_json::json;
use tracing::{debug, warn};

use crate::jsonrpc::types::{Message, Notification};
use crate::socket::stream::FramedWriter;

/// Tracks which agents are subscribed to which resource URIs.
pub type SubscriptionMap = HashMap<String, HashSet<u64>>;

/// Record that an agent has subscribed to a resource URI.
pub fn record_subscription(uri: &str, agent_id: u64, subscriptions: &mut SubscriptionMap) {
    subscriptions
        .entry(uri.to_string())
        .or_default()
        .insert(agent_id);
    debug!(agent_id = agent_id, uri = %uri, "recorded resource subscription");
}

/// Record that an agent has unsubscribed from a resource URI.
pub fn record_unsubscription(uri: &str, agent_id: u64, subscriptions: &mut SubscriptionMap) {
    if let Some(agents) = subscriptions.get_mut(uri) {
        agents.remove(&agent_id);
        if agents.is_empty() {
            subscriptions.remove(uri);
        }
    }
    debug!(agent_id = agent_id, uri = %uri, "removed resource subscription");
}

/// Remove an agent from all subscription sets (on disconnect).
pub fn cleanup_agent_subscriptions(agent_id: u64, subscriptions: &mut SubscriptionMap) {
    subscriptions.retain(|_, agents| {
        agents.remove(&agent_id);
        !agents.is_empty()
    });
    debug!(agent_id = agent_id, "cleaned up all resource subscriptions");
}

/// Handle a server's `notifications/resources/updated` — forward to subscribed agents.
pub async fn handle_resources_updated(
    notif: &Notification,
    server_name: &str,
    subscriptions: &SubscriptionMap,
    agent_writers: &mut HashMap<u64, FramedWriter>,
) {
    let uri = match notif
        .params
        .as_ref()
        .and_then(|p| p.get("uri"))
        .and_then(|v| v.as_str())
    {
        Some(u) => u,
        None => {
            warn!(server = %server_name, "resources/updated notification missing uri");
            return;
        }
    };

    let subscribers = match subscriptions.get(uri) {
        Some(s) if !s.is_empty() => s,
        _ => {
            debug!(server = %server_name, uri = %uri, "no subscribers for updated resource");
            return;
        }
    };

    debug!(
        server = %server_name,
        uri = %uri,
        subscriber_count = subscribers.len(),
        "forwarding resources/updated to subscribers"
    );

    let forward_notif = Notification {
        jsonrpc: "2.0".into(),
        method: crate::mcp::protocol::NOTIF_RESOURCES_UPDATED.into(),
        params: Some(json!({ "uri": uri })),
    };

    for &agent_id in subscribers {
        if let Some(writer) = agent_writers.get_mut(&agent_id) {
            if let Err(e) = writer
                .write_message(&Message::Notification(forward_notif.clone()))
                .await
            {
                warn!(
                    agent_id = agent_id,
                    uri = %uri,
                    error = %e,
                    "failed to forward resources/updated to agent"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscribe_and_unsubscribe() {
        let mut subs = SubscriptionMap::new();

        record_subscription("postgres://schema/tables", 1, &mut subs);
        record_subscription("postgres://schema/tables", 2, &mut subs);
        assert_eq!(subs["postgres://schema/tables"].len(), 2);

        record_unsubscription("postgres://schema/tables", 1, &mut subs);
        assert_eq!(subs["postgres://schema/tables"].len(), 1);

        record_unsubscription("postgres://schema/tables", 2, &mut subs);
        assert!(!subs.contains_key("postgres://schema/tables"));
    }

    #[test]
    fn cleanup_agent_subscriptions_removes_all() {
        let mut subs = SubscriptionMap::new();

        record_subscription("uri-a", 1, &mut subs);
        record_subscription("uri-b", 1, &mut subs);
        record_subscription("uri-a", 2, &mut subs);

        cleanup_agent_subscriptions(1, &mut subs);

        // Agent 1 is gone from everything.
        assert!(!subs.get("uri-a").unwrap().contains(&1));
        assert!(!subs.contains_key("uri-b")); // was only agent 1
        assert!(subs.get("uri-a").unwrap().contains(&2));
    }

    #[test]
    fn unsubscribe_from_nonexistent_uri() {
        let mut subs = SubscriptionMap::new();
        // Should not panic.
        record_unsubscription("nonexistent", 1, &mut subs);
    }

    #[test]
    fn cleanup_empty_map() {
        let mut subs = SubscriptionMap::new();
        cleanup_agent_subscriptions(1, &mut subs);
        assert!(subs.is_empty());
    }
}
