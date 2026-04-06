use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};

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
}

impl IdMap {
    pub fn new() -> Self {
        Self {
            next_id: AtomicI64::new(1),
            pending: HashMap::new(),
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
            },
        );
        kernel_id
    }

    /// Look up and remove a pending request by its kernel-assigned ID.
    ///
    /// Called when a response arrives — completes the correlation.
    pub fn remove(&mut self, kernel_id: &RequestId) -> Option<PendingRequest> {
        self.pending.remove(kernel_id)
    }

    /// Look up a pending request without removing it (e.g. for progress forwarding).
    pub fn get(&self, kernel_id: &RequestId) -> Option<&PendingRequest> {
        self.pending.get(kernel_id)
    }

    /// Number of in-flight requests.
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    /// Remove all pending requests for a given agent (on disconnect).
    pub fn remove_by_agent(&mut self, agent_id: u64) -> Vec<PendingRequest> {
        let mut removed = Vec::new();
        self.pending.retain(|_, v| {
            if v.agent_id == Some(agent_id) {
                removed.push(v.clone());
                false
            } else {
                true
            }
        });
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
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_and_remove() {
        let mut map = IdMap::new();
        let kid = map.insert(Some(1), RequestId::Number(42), "postgres".into(), "tools/call".into());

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
        map.insert(Some(1), RequestId::Number(1), "pg".into(), "tools/call".into());
        map.insert(Some(1), RequestId::Number(2), "gh".into(), "tools/call".into());
        map.insert(Some(2), RequestId::Number(3), "pg".into(), "tools/call".into());

        let removed = map.remove_by_agent(1);
        assert_eq!(removed.len(), 2);
        assert_eq!(map.pending_count(), 1);
    }

    #[test]
    fn remove_by_server() {
        let mut map = IdMap::new();
        map.insert(Some(1), RequestId::Number(1), "pg".into(), "tools/call".into());
        map.insert(Some(2), RequestId::Number(2), "pg".into(), "tools/call".into());
        map.insert(Some(1), RequestId::Number(3), "gh".into(), "tools/call".into());

        let removed = map.remove_by_server("pg");
        assert_eq!(removed.len(), 2);
        assert_eq!(map.pending_count(), 1);
    }
}
