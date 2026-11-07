//! Per-agent and per-server token budget tracking for sampling.
//!
//! Budgets are per-process session — nothing is persisted to disk in
//! Phase 8. The persistent ledger at `/var/lib/kbi/sampling/usage.db`
//! described in the arch doc is deferred to a later phase.

use super::{SamplingReject, SamplingState};

/// Decide how many tokens to reserve for a sampling request.
///
/// Takes the caller's requested `maxTokens` (if any) and clamps it to
/// the profile's per-tool / per-call ceiling.
pub fn estimate_tokens(requested_max: Option<u64>, profile_max: Option<u64>) -> u64 {
    match (requested_max, profile_max) {
        (Some(r), Some(m)) => r.min(m),
        (Some(r), None) => r,
        (None, Some(m)) => m,
        // No hint anywhere — assume a modest default so budgets still move.
        (None, None) => 1_000,
    }
}

/// Reserve `estimated` tokens against both the per-agent and per-server
/// budgets. Initializes fresh entries from the session defaults.
///
/// On failure, no state is mutated. On success, both counters have been
/// decremented by `estimated`.
pub fn check_and_reserve(
    state: &mut SamplingState,
    agent_id: u64,
    server_name: &str,
    estimated: u64,
) -> Result<(), SamplingReject> {
    let agent_remaining = *state
        .agent_budgets
        .entry(agent_id)
        .or_insert(state.default_per_agent);
    let server_remaining = *state
        .server_budgets
        .entry(server_name.to_string())
        .or_insert(state.default_per_server);

    if agent_remaining < estimated || server_remaining < estimated {
        return Err(SamplingReject::BudgetExhausted);
    }

    state
        .agent_budgets
        .insert(agent_id, agent_remaining - estimated);
    state
        .server_budgets
        .insert(server_name.to_string(), server_remaining - estimated);

    Ok(())
}

/// Reconcile actual vs. estimated token usage on the response path.
///
/// - If `actual < estimated`, refund the difference to both counters.
/// - If `actual > estimated`, charge the overage (clamping at zero — we
///   don't push budgets negative, matching the spec of "best effort"
///   accounting).
pub fn reconcile(
    state: &mut SamplingState,
    agent_id: u64,
    server_name: &str,
    estimated: u64,
    actual: u64,
) {
    if actual < estimated {
        let refund = estimated - actual;
        if let Some(v) = state.agent_budgets.get_mut(&agent_id) {
            *v = v.saturating_add(refund);
        }
        if let Some(v) = state.server_budgets.get_mut(server_name) {
            *v = v.saturating_add(refund);
        }
    } else if actual > estimated {
        let overage = actual - estimated;
        if let Some(v) = state.agent_budgets.get_mut(&agent_id) {
            *v = v.saturating_sub(overage);
        }
        if let Some(v) = state.server_budgets.get_mut(server_name) {
            *v = v.saturating_sub(overage);
        }
    }
}

/// Extract the token count from a sampling response's `usage` object.
///
/// MCP responses report either `totalTokens` directly or a pair of
/// `inputTokens`/`outputTokens`. Missing → returns None.
pub fn extract_usage_tokens(usage: &serde_json::Value) -> Option<u64> {
    if let Some(total) = usage.get("totalTokens").and_then(|v| v.as_u64()) {
        return Some(total);
    }
    let input = usage
        .get("inputTokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let output = usage
        .get("outputTokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    if input == 0 && output == 0 {
        None
    } else {
        Some(input + output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn estimate_clamps_to_profile() {
        assert_eq!(estimate_tokens(Some(5000), Some(2000)), 2000);
        assert_eq!(estimate_tokens(Some(500), Some(2000)), 500);
        assert_eq!(estimate_tokens(None, Some(2000)), 2000);
        assert_eq!(estimate_tokens(Some(1500), None), 1500);
        assert_eq!(estimate_tokens(None, None), 1_000);
    }

    #[test]
    fn reserve_within_budget_succeeds() {
        let mut state = SamplingState::new(10_000, 5_000);
        assert!(check_and_reserve(&mut state, 1, "pg", 1000).is_ok());
        assert_eq!(state.agent_budgets[&1], 9_000);
        assert_eq!(state.server_budgets["pg"], 4_000);
    }

    #[test]
    fn reserve_agent_overdraft_rejects() {
        let mut state = SamplingState::new(500, 10_000);
        assert!(matches!(
            check_and_reserve(&mut state, 1, "pg", 1000),
            Err(SamplingReject::BudgetExhausted)
        ));
        // Unchanged on failure (entries do get created lazily though).
        assert_eq!(state.agent_budgets[&1], 500);
        assert_eq!(state.server_budgets["pg"], 10_000);
    }

    #[test]
    fn reserve_server_overdraft_rejects() {
        let mut state = SamplingState::new(10_000, 500);
        assert!(matches!(
            check_and_reserve(&mut state, 1, "pg", 1000),
            Err(SamplingReject::BudgetExhausted)
        ));
    }

    #[test]
    fn reconcile_refunds_overestimate() {
        let mut state = SamplingState::new(10_000, 5_000);
        check_and_reserve(&mut state, 1, "pg", 2_000).unwrap();
        assert_eq!(state.agent_budgets[&1], 8_000);
        assert_eq!(state.server_budgets["pg"], 3_000);

        reconcile(&mut state, 1, "pg", 2_000, 500);

        assert_eq!(state.agent_budgets[&1], 9_500);
        assert_eq!(state.server_budgets["pg"], 4_500);
    }

    #[test]
    fn reconcile_charges_overage() {
        let mut state = SamplingState::new(10_000, 5_000);
        check_and_reserve(&mut state, 1, "pg", 1_000).unwrap();
        reconcile(&mut state, 1, "pg", 1_000, 1_500);

        assert_eq!(state.agent_budgets[&1], 8_500);
        assert_eq!(state.server_budgets["pg"], 3_500);
    }

    #[test]
    fn reconcile_saturates_at_zero() {
        let mut state = SamplingState::new(100, 100);
        check_and_reserve(&mut state, 1, "pg", 50).unwrap();
        // Massive overage should clamp, not underflow.
        reconcile(&mut state, 1, "pg", 50, 10_000);
        assert_eq!(state.agent_budgets[&1], 0);
        assert_eq!(state.server_budgets["pg"], 0);
    }

    #[test]
    fn extract_usage_totaltokens() {
        let u = json!({"totalTokens": 321});
        assert_eq!(extract_usage_tokens(&u), Some(321));
    }

    #[test]
    fn extract_usage_input_output_sum() {
        let u = json!({"inputTokens": 100, "outputTokens": 50});
        assert_eq!(extract_usage_tokens(&u), Some(150));
    }

    #[test]
    fn extract_usage_empty_returns_none() {
        let u = json!({});
        assert_eq!(extract_usage_tokens(&u), None);
    }
}
