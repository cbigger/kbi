//! Active-request validation and round counting for sampling.
//!
//! A backend server is only allowed to send `sampling/createMessage` while
//! it has an active `tools/call` in flight. The validator scans the IdMap
//! for such a call and also tracks how many sampling rounds it has used.

use crate::boot::sequence::SamplingProfile;
use crate::jsonrpc::types::RequestId;
use crate::old_router::id_map::IdMap;

use super::SamplingReject;

/// Information about the tool call that is sponsoring a sampling request.
#[derive(Debug, Clone)]
pub struct ActiveCall {
    /// Kernel ID of the parent `tools/call`.
    pub kernel_id: RequestId,
    /// Bare tool name (e.g. "analyze").
    pub tool_name: String,
    /// Agent that issued the tool call.
    pub agent_id: u64,
}

/// Scan the IdMap for a pending `tools/call` from `server_name`.
///
/// Picks the most recently inserted call (highest numeric kernel ID) if
/// multiple are in flight. Returns `Err(NoActiveCall)` when no match.
pub fn find_active_tool_call(
    id_map: &IdMap,
    server_name: &str,
) -> Result<ActiveCall, SamplingReject> {
    let mut best: Option<(i64, ActiveCall)> = None;

    for (kernel_id, pending) in id_map.iter() {
        if pending.server_name != server_name {
            continue;
        }
        if pending.method != crate::mcp::protocol::METHOD_TOOLS_CALL {
            continue;
        }
        let Some(tool_name) = pending.originating_tool_name.as_ref() else {
            continue;
        };
        let Some(agent_id) = pending.agent_id else {
            continue;
        };

        let numeric = match kernel_id {
            RequestId::Number(n) => *n,
            RequestId::String(_) => 0,
        };

        let call = ActiveCall {
            kernel_id: kernel_id.clone(),
            tool_name: tool_name.clone(),
            agent_id,
        };

        best = match best {
            None => Some((numeric, call)),
            Some((prev_n, _)) if numeric > prev_n => Some((numeric, call)),
            Some(other) => Some(other),
        };
    }

    best.map(|(_, c)| c).ok_or(SamplingReject::NoActiveCall)
}

/// Increment and check the sampling round count for an active tool call.
///
/// The round count is incremented *before* the limit is checked, so the
/// first sampling call takes the count from 0 → 1 and compares 1 against
/// the max. A profile without a configured max defaults to 3 rounds
/// (matching the arch doc example).
pub fn check_round_count(
    id_map: &mut IdMap,
    kernel_id: &RequestId,
    profile: &SamplingProfile,
    tool: &str,
) -> Result<u32, SamplingReject> {
    let max_rounds = profile.tool_max_rounds(tool).unwrap_or(3);
    let new_count = id_map
        .increment_sampling_round(kernel_id)
        .ok_or(SamplingReject::NoActiveCall)?;
    if new_count > max_rounds {
        Err(SamplingReject::RoundLimitExceeded)
    } else {
        Ok(new_count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn profile() -> SamplingProfile {
        serde_json::from_value(json!({
            "server": "postgres",
            "ring": 1,
            "sampling_enabled": true,
            "tools_with_sampling": {"analyze": {"max_rounds": 2}},
            "limits": {"max_rounds_per_invocation": 3}
        }))
        .unwrap()
    }

    #[test]
    fn find_active_returns_matching_call() {
        let mut map = IdMap::new();
        let kid = map.insert(
            Some(7),
            RequestId::Number(42),
            "postgres".into(),
            "tools/call".into(),
        );
        map.set_originating_tool(&kid, "analyze".into());
        // Unrelated call that should be skipped.
        map.insert(
            Some(8),
            RequestId::Number(1),
            "github".into(),
            "tools/call".into(),
        );

        let active = find_active_tool_call(&map, "postgres").unwrap();
        assert_eq!(active.tool_name, "analyze");
        assert_eq!(active.agent_id, 7);
    }

    #[test]
    fn find_active_returns_newest() {
        let mut map = IdMap::new();
        let k1 = map.insert(
            Some(1),
            RequestId::Number(1),
            "pg".into(),
            "tools/call".into(),
        );
        map.set_originating_tool(&k1, "analyze".into());
        let k2 = map.insert(
            Some(2),
            RequestId::Number(2),
            "pg".into(),
            "tools/call".into(),
        );
        map.set_originating_tool(&k2, "explain".into());

        let active = find_active_tool_call(&map, "pg").unwrap();
        // k2 has the higher numeric kernel ID.
        assert_eq!(active.tool_name, "explain");
        assert_eq!(active.agent_id, 2);
    }

    #[test]
    fn find_active_no_match_rejects() {
        let map = IdMap::new();
        assert!(matches!(
            find_active_tool_call(&map, "postgres"),
            Err(SamplingReject::NoActiveCall)
        ));
    }

    #[test]
    fn find_active_ignores_calls_without_tool_name() {
        let mut map = IdMap::new();
        map.insert(
            Some(1),
            RequestId::Number(1),
            "pg".into(),
            "tools/call".into(),
        );
        // tool_name deliberately not set.
        assert!(matches!(
            find_active_tool_call(&map, "pg"),
            Err(SamplingReject::NoActiveCall)
        ));
    }

    #[test]
    fn round_counting_respects_tool_override() {
        let mut map = IdMap::new();
        let kid = map.insert(
            Some(1),
            RequestId::Number(1),
            "pg".into(),
            "tools/call".into(),
        );
        map.set_originating_tool(&kid, "analyze".into());

        let p = profile();
        // max_rounds for "analyze" is 2.
        assert_eq!(check_round_count(&mut map, &kid, &p, "analyze").unwrap(), 1);
        assert_eq!(check_round_count(&mut map, &kid, &p, "analyze").unwrap(), 2);
        assert!(matches!(
            check_round_count(&mut map, &kid, &p, "analyze"),
            Err(SamplingReject::RoundLimitExceeded)
        ));
    }

    #[test]
    fn round_counting_falls_through_to_limits() {
        let mut map = IdMap::new();
        let kid = map.insert(
            Some(1),
            RequestId::Number(1),
            "pg".into(),
            "tools/call".into(),
        );
        map.set_originating_tool(&kid, "other".into());

        let p = profile();
        // "other" uses limits.max_rounds_per_invocation = 3.
        for expected in 1..=3 {
            assert_eq!(
                check_round_count(&mut map, &kid, &p, "other").unwrap(),
                expected
            );
        }
        assert!(matches!(
            check_round_count(&mut map, &kid, &p, "other"),
            Err(SamplingReject::RoundLimitExceeded)
        ));
    }

    #[test]
    fn round_counting_unknown_call_errors() {
        let mut map = IdMap::new();
        let p = profile();
        assert!(matches!(
            check_round_count(&mut map, &RequestId::Number(999), &p, "analyze"),
            Err(SamplingReject::NoActiveCall)
        ));
    }
}
