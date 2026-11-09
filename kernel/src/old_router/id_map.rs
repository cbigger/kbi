use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};

use serde_json::Value;

use crate::jsonrpc::types::RequestId;

/// Tracks the origin of in-flight requests so responses can be routed back.
#[derive(Debug, Clone)]
pub struct PendingRequest {
    /// The original ID from the sender.
    pub original_id: RequestId,
    /// Which agent session sent this (for agent→server requests).
    pub agent_id: Option<u64>,
    /// Which server this was forwarded to.
    pub server_name: String,
    /// The MCP method of the original request.
    pub method: String,
    /// The agent's original progress token (if any). Stored so we can
    /// rewrite the kernel-assigned token back to the agent's token when
    /// forwarding progress notifications.
    pub progress_token: Option<Value>,
    /// For `tools/call` requests, the bare tool name (without namespace
    /// prefix). Used by the sampling pipeline to look up the originating
    /// tool in the server's sampling profile allowlist. `None` for all
    /// other methods.
    pub originating_tool_name: Option<String>,
    /// Number of `sampling/createMessage` rounds already completed against
    /// this pending tool call. Incremented by the sampling validator.
    pub sampling_round_count: u32,
}

/// Bidirectional request ID rewriter and correlation tracker.
///
/// When the kernel forwards a request from agent to server (or server to agent),
/// it replaces the original request ID with a kernel-internal ID. This ensures
/// IDs don't collide across agents and allows the kernel to route responses.
pub struct IdMap {
    /// Monotonic counter for generating unique kernel-side IDs.
    next_id: AtomicI64,

    /// Map from kernel-assigned ID → original request info.
    pending: HashMap<RequestId, PendingRequest>,

    /// Reverse index: kernel-assigned progress token string → kernel request ID.
    /// Used to look up the originating request when a server sends a progress notification.
    progress_tokens: HashMap<String, RequestId>,
}

impl IdMap {
    pub fn new() -> Self {
        Self {
            next_id: AtomicI64::new(1),
            pending: HashMap::new(),
            progress_tokens: HashMap::new(),
        }
    }

    /// Allocate a new kernel-side request ID.
    pub fn next_id(&self) -> RequestId {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        RequestId::Number(id)
    }

    /// Register a forwarded request.
    ///
    /// Returns the kernel-assigned ID that should replace the original in the
    /// forwarded message.
    pub fn insert(
        &mut self,
        agent_id: Option<u64>,
        original_id: RequestId,
        server_name: String,
        method: String,
    ) -> RequestId {
        let kernel_id = self.next_id();
        self.pending.insert(
            kernel_id.clone(),
            PendingRequest {
                original_id,
                agent_id,
                server_name,
                method,
                progress_token: None,
                originating_tool_name: None,
                sampling_round_count: 0,
            },
        );
        kernel_id
    }

    /// Register a forwarded request that includes a progress token.
    ///
    /// Extracts `_meta.progressToken` from the request params, stores the
    /// original agent token, and returns a kernel-assigned progress token
    /// string that should replace it in the forwarded request.
    ///
    /// Returns `(kernel_request_id, Option<kernel_progress_token>)`.
    pub fn insert_with_progress(
        &mut self,
        agent_id: Option<u64>,
        original_id: RequestId,
        server_name: String,
        method: String,
        agent_progress_token: Option<Value>,
    ) -> (RequestId, Option<String>) {
        let kernel_id = self.next_id();

        let kernel_progress_token = agent_progress_token.as_ref().map(|_| {
            let token = format!("kbi-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
            self.progress_tokens
                .insert(token.clone(), kernel_id.clone());
            token
        });

        self.pending.insert(
            kernel_id.clone(),
            PendingRequest {
                original_id,
                agent_id,
                server_name,
                method,
                progress_token: agent_progress_token,
                originating_tool_name: None,
                sampling_round_count: 0,
            },
        );

        (kernel_id, kernel_progress_token)
    }

    /// Attach the originating tool name to an existing pending request.
    ///
    /// Called by the dispatcher right after `insert()` for `tools/call`
    /// forwards so the sampling pipeline can later look up the tool name
    /// when the server sends `sampling/createMessage`.
    pub fn set_originating_tool(&mut self, kernel_id: &RequestId, tool_name: String) {
        if let Some(pending) = self.pending.get_mut(kernel_id) {
            pending.originating_tool_name = Some(tool_name);
        }
    }

    /// Increment the sampling round counter on an existing pending request.
    ///
    /// Returns the new count after incrementing.
    pub fn increment_sampling_round(&mut self, kernel_id: &RequestId) -> Option<u32> {
        let pending = self.pending.get_mut(kernel_id)?;
        pending.sampling_round_count = pending.sampling_round_count.saturating_add(1);
        Some(pending.sampling_round_count)
    }

    /// Iterate over all pending requests (read-only).
    ///
    /// Used by the sampling validator to scan for active tool calls from
    /// a given server.
    pub fn iter(&self) -> impl Iterator<Item = (&RequestId, &PendingRequest)> {
        self.pending.iter()
    }

    /// Look up and remove a pending request by its kernel-assigned ID.
    ///
    /// Called when a response arrives — completes the correlation.
    pub fn remove(&mut self, kernel_id: &RequestId) -> Option<PendingRequest> {
        let pending = self.pending.remove(kernel_id)?;
        // Clean up any associated progress token.
        self.progress_tokens.retain(|_, kid| kid != kernel_id);
        Some(pending)
    }

    /// Look up a pending request without removing it (e.g. for progress forwarding).
    pub fn get(&self, kernel_id: &RequestId) -> Option<&PendingRequest> {
        self.pending.get(kernel_id)
    }

    /// Number of in-flight requests.
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    /// Look up a pending request by a kernel-assigned progress token.
    ///
    /// Used when a server sends `notifications/progress` — we need to find
    /// the originating agent and their original progress token.
    pub fn find_by_progress_token(&self, token: &str) -> Option<(&RequestId, &PendingRequest)> {
        let kernel_id = self.progress_tokens.get(token)?;
        let pending = self.pending.get(kernel_id)?;
        Some((kernel_id, pending))
    }

    /// Find a pending request by the agent's original request ID.
    ///
    /// Used for cancellation propagation — the agent sends `notifications/cancelled`
    /// with their original request ID, and we need the kernel-assigned ID to forward
    /// the cancellation to the server.
    pub fn find_by_original_id(
        &self,
        agent_id: u64,
        original_id: &RequestId,
    ) -> Option<(&RequestId, &PendingRequest)> {
        self.pending
            .iter()
            .find(|(_, v)| v.agent_id == Some(agent_id) && v.original_id == *original_id)
    }

    /// Remove all pending requests for a given agent (on disconnect).
    pub fn remove_by_agent(&mut self, agent_id: u64) -> Vec<PendingRequest> {
        let mut removed_ids = Vec::new();
        let mut removed = Vec::new();
        self.pending.retain(|k, v| {
            if v.agent_id == Some(agent_id) {
                removed_ids.push(k.clone());
                removed.push(v.clone());
                false
            } else {
                true
            }
        });
        // Clean up progress tokens for removed requests.
        self.progress_tokens
            .retain(|_, kid| !removed_ids.contains(kid));
        removed
    }

    /// Remove all pending requests targeting a given server (on server disconnect).
    pub fn remove_by_server(&mut self, server_name: &str) -> Vec<(RequestId, PendingRequest)> {
        let mut removed = Vec::new();
        self.pending.retain(|k, v| {
            if v.server_name == server_name {
                removed.push((k.clone(), v.clone()));
                false
            } else {
                true
            }
        });
        // Clean up progress tokens for removed requests.
        let removed_ids: Vec<_> = removed.iter().map(|(k, _)| k.clone()).collect();
        self.progress_tokens
            .retain(|_, kid| !removed_ids.contains(kid));
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn insert_and_remove() {
        let mut map = IdMap::new();
        let kid = map.insert(
            Some(1),
            RequestId::Number(42),
            "postgres".into(),
            "tools/call".into(),
        );

        assert_eq!(map.pending_count(), 1);

        let pending = map.remove(&kid).unwrap();
        assert_eq!(pending.original_id, RequestId::Number(42));
        assert_eq!(pending.agent_id, Some(1));
        assert_eq!(pending.server_name, "postgres");

        assert_eq!(map.pending_count(), 0);
    }

    #[test]
    fn ids_are_unique() {
        let map = IdMap::new();
        let a = map.next_id();
        let b = map.next_id();
        assert_ne!(a, b);
    }

    #[test]
    fn remove_by_agent() {
        let mut map = IdMap::new();
        map.insert(
            Some(1),
            RequestId::Number(1),
            "pg".into(),
            "tools/call".into(),
        );
        map.insert(
            Some(1),
            RequestId::Number(2),
            "gh".into(),
            "tools/call".into(),
        );
        map.insert(
            Some(2),
            RequestId::Number(3),
            "pg".into(),
            "tools/call".into(),
        );

        let removed = map.remove_by_agent(1);
        assert_eq!(removed.len(), 2);
        assert_eq!(map.pending_count(), 1);
    }

    #[test]
    fn remove_by_server() {
        let mut map = IdMap::new();
        map.insert(
            Some(1),
            RequestId::Number(1),
            "pg".into(),
            "tools/call".into(),
        );
        map.insert(
            Some(2),
            RequestId::Number(2),
            "pg".into(),
            "tools/call".into(),
        );
        map.insert(
            Some(1),
            RequestId::Number(3),
            "gh".into(),
            "tools/call".into(),
        );

        let removed = map.remove_by_server("pg");
        assert_eq!(removed.len(), 2);
        assert_eq!(map.pending_count(), 1);
    }

    #[test]
    fn insert_with_progress_token() {
        let mut map = IdMap::new();
        let (kid, kernel_token) = map.insert_with_progress(
            Some(1),
            RequestId::Number(10),
            "pg".into(),
            "tools/call".into(),
            Some(json!("agent-token-1")),
        );

        assert!(kernel_token.is_some());
        let kernel_token = kernel_token.unwrap();
        assert!(kernel_token.starts_with("kbi-"));

        // Look up by progress token.
        let (found_kid, pending) = map.find_by_progress_token(&kernel_token).unwrap();
        assert_eq!(*found_kid, kid);
        assert_eq!(pending.progress_token, Some(json!("agent-token-1")));
        assert_eq!(pending.agent_id, Some(1));
    }

    #[test]
    fn insert_with_no_progress_token() {
        let mut map = IdMap::new();
        let (_kid, kernel_token) = map.insert_with_progress(
            Some(1),
            RequestId::Number(10),
            "pg".into(),
            "tools/call".into(),
            None,
        );

        assert!(kernel_token.is_none());
    }

    #[test]
    fn remove_cleans_up_progress_token() {
        let mut map = IdMap::new();
        let (kid, kernel_token) = map.insert_with_progress(
            Some(1),
            RequestId::Number(10),
            "pg".into(),
            "tools/call".into(),
            Some(json!("agent-token-1")),
        );

        let kernel_token = kernel_token.unwrap();
        assert!(map.find_by_progress_token(&kernel_token).is_some());

        map.remove(&kid);
        assert!(map.find_by_progress_token(&kernel_token).is_none());
    }

    #[test]
    fn remove_by_agent_cleans_up_progress_tokens() {
        let mut map = IdMap::new();
        let (_kid, kernel_token) = map.insert_with_progress(
            Some(1),
            RequestId::Number(10),
            "pg".into(),
            "tools/call".into(),
            Some(json!("agent-token-1")),
        );
        map.insert(
            Some(2),
            RequestId::Number(20),
            "pg".into(),
            "tools/call".into(),
        );

        let kernel_token = kernel_token.unwrap();
        map.remove_by_agent(1);

        assert!(map.find_by_progress_token(&kernel_token).is_none());
        assert_eq!(map.pending_count(), 1);
    }

    #[test]
    fn set_originating_tool_attaches_name() {
        let mut map = IdMap::new();
        let kid = map.insert(
            Some(1),
            RequestId::Number(10),
            "postgres".into(),
            "tools/call".into(),
        );

        assert_eq!(map.get(&kid).unwrap().originating_tool_name, None);

        map.set_originating_tool(&kid, "analyze".into());

        let pending = map.get(&kid).unwrap();
        assert_eq!(pending.originating_tool_name.as_deref(), Some("analyze"));
        assert_eq!(pending.sampling_round_count, 0);
    }

    #[test]
    fn increment_sampling_round() {
        let mut map = IdMap::new();
        let kid = map.insert(
            Some(1),
            RequestId::Number(10),
            "postgres".into(),
            "tools/call".into(),
        );

        assert_eq!(map.increment_sampling_round(&kid), Some(1));
        assert_eq!(map.increment_sampling_round(&kid), Some(2));
        assert_eq!(map.increment_sampling_round(&kid), Some(3));
        assert_eq!(map.get(&kid).unwrap().sampling_round_count, 3);

        // Unknown ID returns None.
        assert_eq!(map.increment_sampling_round(&RequestId::Number(999)), None);
    }

    #[test]
    fn iter_scans_pending() {
        let mut map = IdMap::new();
        map.insert(
            Some(1),
            RequestId::Number(1),
            "pg".into(),
            "tools/call".into(),
        );
        map.insert(
            Some(2),
            RequestId::Number(2),
            "gh".into(),
            "tools/list".into(),
        );
        map.insert(
            Some(1),
            RequestId::Number(3),
            "pg".into(),
            "tools/call".into(),
        );

        let pg_calls: Vec<_> = map
            .iter()
            .filter(|(_, p)| p.server_name == "pg" && p.method == "tools/call")
            .collect();
        assert_eq!(pg_calls.len(), 2);
    }

    #[test]
    fn find_by_original_id() {
        let mut map = IdMap::new();
        map.insert(
            Some(1),
            RequestId::Number(42),
            "pg".into(),
            "tools/call".into(),
        );
        map.insert(
            Some(2),
            RequestId::Number(42),
            "gh".into(),
            "tools/call".into(),
        );

        // Find agent 1's request with original ID 42.
        let (_kid, pending) = map.find_by_original_id(1, &RequestId::Number(42)).unwrap();
        assert_eq!(pending.server_name, "pg");
        assert_eq!(pending.agent_id, Some(1));

        // Agent 2 also has ID 42 but different server.
        let (_, pending2) = map.find_by_original_id(2, &RequestId::Number(42)).unwrap();
        assert_eq!(pending2.server_name, "gh");

        // Agent 3 has no such request.
        assert!(map.find_by_original_id(3, &RequestId::Number(42)).is_none());
    }
}
