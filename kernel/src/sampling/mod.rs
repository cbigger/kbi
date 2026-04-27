//! Sampling relay — kernel-side enforcement of the MCP `sampling/createMessage`
//! pipeline described in `docs/architecture.md` Section 11.
//!
//! The pipeline runs when a backend server asks the agent's LLM to sample
//! text on its behalf. The kernel validates, filters, budgets, and
//! optionally flags the request before forwarding it to the originating
//! agent. The response path reconciles token usage and checks for any
//! cross-service tool use smuggled into the sampling reply.

pub mod budget;
pub mod policy;
pub mod relay;
pub mod tool_filter;
pub mod validator;

use std::collections::HashMap;

use crate::jsonrpc::types::RequestId;

/// Reason a sampling request was rejected. Mapped to a JSON-RPC error
/// response sent back to the originating server.
#[derive(Debug, Clone)]
pub enum SamplingReject {
    /// No active tool call from this server — the server is trying to
    /// sample out of band.
    NoActiveCall,
    /// Server has no sampling profile installed, or sampling is disabled
    /// for this server (e.g. ring 2 default).
    SamplingDisabled,
    /// Originating tool is not in the profile's `tools_with_sampling` allowlist.
    ToolNotAllowed,
    /// Round count on this tool call exceeded `max_rounds_per_invocation`.
    RoundLimitExceeded,
    /// Either the per-agent or per-server token budget is exhausted.
    BudgetExhausted,
    /// Content policy violation (message too long, system prompt not allowed,
    /// or ring-2 heuristic inspection fired).
    ContentPolicyViolation,
    /// Agent does not declare sampling capability and no fallback is configured.
    AgentCannotSample,
    /// Internal error (e.g. writer missing).
    Internal(String),
}

impl SamplingReject {
    /// Short, non-revealing error message safe to send back to the server.
    /// Per arch doc guidance, we do NOT leak pipeline internals.
    pub fn error_message(&self) -> &'static str {
        match self {
            SamplingReject::NoActiveCall => "sampling rejected: no active tool call",
            SamplingReject::SamplingDisabled => "sampling rejected: not enabled",
            SamplingReject::ToolNotAllowed => "sampling rejected: tool not permitted",
            SamplingReject::RoundLimitExceeded => "sampling rejected: limit exceeded",
            SamplingReject::BudgetExhausted => "sampling rejected: budget exhausted",
            SamplingReject::ContentPolicyViolation => "sampling rejected: content policy",
            SamplingReject::AgentCannotSample => "sampling rejected: no sampling client",
            SamplingReject::Internal(_) => "sampling rejected: internal error",
        }
    }

    /// JSON-RPC error code. Reuse -32603 (internal error) for all rejects
    /// to avoid leaking which specific check fired.
    pub fn error_code(&self) -> i64 {
        -32603
    }
}

/// Per-call state recorded when the kernel forwards `sampling/createMessage`
/// to an agent. Used on the response path to reconcile budgets and to find
/// the originating server.
#[derive(Debug, Clone)]
pub struct SamplingCall {
    /// Agent this sampling request was forwarded to.
    pub agent_id: u64,
    /// Server that originated the sampling request.
    pub originating_server: String,
    /// Kernel ID of the parent `tools/call` that triggered this sampling round.
    pub parent_request_id: RequestId,
    /// Tokens reserved upfront against the budgets; reconciled on response.
    pub estimated_tokens: u64,
}

/// Runtime state for the sampling pipeline: per-agent / per-server budgets
/// plus the set of in-flight sampling calls awaiting an agent response.
#[derive(Debug, Default)]
pub struct SamplingState {
    /// Remaining tokens for each agent this session. Lazily initialized from
    /// `default_per_agent` on first charge.
    pub(crate) agent_budgets: HashMap<u64, u64>,
    /// Remaining tokens for each server this session. Lazily initialized
    /// from `default_per_server` on first charge.
    pub(crate) server_budgets: HashMap<String, u64>,
    /// Active in-flight sampling requests keyed by kernel ID.
    pub(crate) active: HashMap<RequestId, SamplingCall>,
    /// Session default budget for any agent not yet seen.
    pub default_per_agent: u64,
    /// Session default budget for any server not yet seen.
    pub default_per_server: u64,
}

impl SamplingState {
    /// Construct with the given default budgets (from `kernel.toml` `[sampling]`).
    pub fn new(default_per_agent: u64, default_per_server: u64) -> Self {
        Self {
            agent_budgets: HashMap::new(),
            server_budgets: HashMap::new(),
            active: HashMap::new(),
            default_per_agent,
            default_per_server,
        }
    }

    /// Drop all state associated with a disconnected agent.
    pub fn cleanup_agent(&mut self, agent_id: u64) {
        self.agent_budgets.remove(&agent_id);
        self.active.retain(|_, call| call.agent_id != agent_id);
    }

    /// Drop all state associated with a disconnected server.
    pub fn cleanup_server(&mut self, server_name: &str) {
        self.server_budgets.remove(server_name);
        self.active
            .retain(|_, call| call.originating_server != server_name);
    }

    /// Return the number of active sampling calls (used by tests).
    pub fn active_count(&self) -> usize {
        self.active.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_messages_are_opaque() {
        // Ensure the error messages don't leak internal state.
        let msgs = [
            SamplingReject::NoActiveCall.error_message(),
            SamplingReject::SamplingDisabled.error_message(),
            SamplingReject::ToolNotAllowed.error_message(),
            SamplingReject::RoundLimitExceeded.error_message(),
            SamplingReject::BudgetExhausted.error_message(),
            SamplingReject::ContentPolicyViolation.error_message(),
            SamplingReject::AgentCannotSample.error_message(),
        ];
        for m in msgs {
            assert!(m.starts_with("sampling rejected:"));
            // No numbers, tool names, or counts leaked.
            assert!(!m.contains('0'));
            assert!(!m.contains('1'));
        }
    }

    #[test]
    fn cleanup_agent_removes_budget_and_calls() {
        let mut state = SamplingState::new(1000, 500);
        state.agent_budgets.insert(1, 800);
        state.agent_budgets.insert(2, 900);
        state.active.insert(
            RequestId::Number(10),
            SamplingCall {
                agent_id: 1,
                originating_server: "postgres".into(),
                parent_request_id: RequestId::Number(5),
                estimated_tokens: 200,
            },
        );
        state.active.insert(
            RequestId::Number(11),
            SamplingCall {
                agent_id: 2,
                originating_server: "github".into(),
                parent_request_id: RequestId::Number(6),
                estimated_tokens: 100,
            },
        );

        state.cleanup_agent(1);

        assert!(!state.agent_budgets.contains_key(&1));
        assert!(state.agent_budgets.contains_key(&2));
        assert_eq!(state.active_count(), 1);
    }

    #[test]
    fn cleanup_server_removes_budget_and_calls() {
        let mut state = SamplingState::new(1000, 500);
        state.server_budgets.insert("postgres".into(), 400);
        state.active.insert(
            RequestId::Number(10),
            SamplingCall {
                agent_id: 1,
                originating_server: "postgres".into(),
                parent_request_id: RequestId::Number(5),
                estimated_tokens: 200,
            },
        );

        state.cleanup_server("postgres");

        assert!(!state.server_budgets.contains_key("postgres"));
        assert_eq!(state.active_count(), 0);
    }
}
