//! Top-level orchestration of the sampling pipeline.
//!
//! `handle_sampling_request` runs the full arch-doc Section 11 pipeline
//! against an incoming server→client `sampling/createMessage` request and
//! either forwards it to the originating agent or returns a JSON-RPC error
//! response to the server. `handle_sampling_response` runs on the return
//! path, reconciling token usage and checking for cross-service tool use.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{json, Value};
use tokio::sync::Mutex;
use tracing::{debug, info, warn};

use crate::boot::sequence::SamplingProfile;
use crate::jsonrpc::types::{Message, Request, RequestId, Response, RpcError};
use crate::mcp::protocol;
use crate::old_router::id_map::IdMap;
use crate::old_router::table::RoutingTable;
use crate::sessions::AgentSession;
use crate::socket::stream::FramedWriter;

use super::{budget, policy, tool_filter, validator, SamplingCall, SamplingReject, SamplingState};

/// Arguments passed into the pipeline. Kept as a bundle so tests can
/// construct a fixture without replicating the whole Kernel struct.
pub struct SamplingContext<'a> {
    pub server_name: &'a str,
    pub id_map: &'a mut IdMap,
    pub routing_table: &'a RoutingTable,
    pub sampling_profiles: &'a HashMap<String, SamplingProfile>,
    pub sampling_state: &'a mut SamplingState,
    pub agent_sessions: &'a HashMap<u64, AgentSession>,
    pub agent_writers: &'a mut HashMap<u64, FramedWriter>,
    pub server_writers: &'a mut HashMap<String, FramedWriter>,
}

/// Entry point from `handle_server_messages`. Acquires the kernel lock and
/// runs the pipeline end-to-end.
pub async fn handle_sampling_request(
    request: Request,
    server_name: &str,
    kernel: &Arc<Mutex<crate::Kernel>>,
) {
    let mut k = kernel.lock().await;
    let k = &mut *k;

    let mut ctx = SamplingContext {
        server_name,
        id_map: &mut k.id_map,
        routing_table: &k.routing_table,
        sampling_profiles: &k.sampling_profiles,
        sampling_state: &mut k.sampling_state,
        agent_sessions: &k.agent_sessions,
        agent_writers: &mut k.agent_writers,
        server_writers: &mut k.server_writers,
    };

    run_pipeline(request, &mut ctx).await;
}

/// Pure pipeline — separated from `handle_sampling_request` so unit tests
/// can drive it without constructing a `Kernel`.
pub async fn run_pipeline<'a>(request: Request, ctx: &mut SamplingContext<'a>) {
    let original_id = request.id.clone();
    let params = request
        .params
        .clone()
        .unwrap_or_else(|| Value::Object(Default::default()));

    // --- 1. Active request validation ------------------------------------
    let active = match validator::find_active_tool_call(ctx.id_map, ctx.server_name) {
        Ok(a) => a,
        Err(reject) => {
            reject_to_server(original_id, reject, ctx).await;
            return;
        }
    };

    // --- 2. Profile lookup -----------------------------------------------
    // Clone the profile out to drop the borrow on ctx.sampling_profiles
    // before we start mutating other ctx fields.
    let profile = match policy::load_profile(ctx.sampling_profiles, ctx.server_name) {
        Ok(p) => p.clone(),
        Err(reject) => {
            reject_to_server(original_id, reject, ctx).await;
            return;
        }
    };

    // --- 3. Allowlist check ----------------------------------------------
    if let Err(reject) = policy::check_tool_allowed(&profile, &active.tool_name) {
        reject_to_server(original_id, reject, ctx).await;
        return;
    }

    // --- 4. Round counting -----------------------------------------------
    let round = match validator::check_round_count(
        ctx.id_map,
        &active.kernel_id,
        &profile,
        &active.tool_name,
    ) {
        Ok(n) => n,
        Err(reject) => {
            reject_to_server(original_id, reject, ctx).await;
            return;
        }
    };

    // --- 5. Token budget -------------------------------------------------
    let requested_max = params.get("maxTokens").and_then(|v| v.as_u64());
    let profile_max = profile.tool_max_tokens(&active.tool_name);
    let estimated = budget::estimate_tokens(requested_max, profile_max);
    if let Err(reject) = budget::check_and_reserve(
        ctx.sampling_state,
        active.agent_id,
        ctx.server_name,
        estimated,
    ) {
        reject_to_server(original_id, reject, ctx).await;
        return;
    }

    // --- 6. Content policy -----------------------------------------------
    if let Err(reject) = policy::check_content(&profile, &params) {
        // Refund the reservation — we're bouncing the request.
        budget::reconcile(
            ctx.sampling_state,
            active.agent_id,
            ctx.server_name,
            estimated,
            0,
        );
        reject_to_server(original_id, reject, ctx).await;
        return;
    }

    // From here on, mutate a working copy of params.
    let mut params = params;

    // --- 7. Tool filtering -----------------------------------------------
    let stripped = tool_filter::filter_tools(&mut params, ctx.server_name, ctx.routing_table);
    if stripped > 0 {
        info!(
            server = %ctx.server_name,
            agent_id = active.agent_id,
            stripped_tools = stripped,
            "stripped cross-service tools from sampling request"
        );
    }

    // --- 8. Confirmation flag --------------------------------------------
    let needs_confirmation =
        profile.confirmation_required() && !(profile.confirmation_first_only() && round > 1);
    if needs_confirmation {
        let meta = params
            .as_object_mut()
            .expect("params must be an object")
            .entry("_meta".to_string())
            .or_insert_with(|| json!({}));
        if let Some(meta_obj) = meta.as_object_mut() {
            let kbi = meta_obj
                .entry("kbi".to_string())
                .or_insert_with(|| json!({}));
            if let Some(kbi_obj) = kbi.as_object_mut() {
                kbi_obj.insert("confirmation_required".into(), json!(true));
            }
        }
    }

    // --- 9. Verify agent supports sampling -------------------------------
    let supports_sampling = ctx
        .agent_sessions
        .get(&active.agent_id)
        .map(|s| s.supports_sampling)
        .unwrap_or(false);
    if !supports_sampling {
        // TODO Phase 8.5: fall back to sampling server when configured.
        budget::reconcile(
            ctx.sampling_state,
            active.agent_id,
            ctx.server_name,
            estimated,
            0,
        );
        reject_to_server(original_id, SamplingReject::AgentCannotSample, ctx).await;
        return;
    }

    // --- 10. Forward to the agent ----------------------------------------
    let kernel_id = ctx.id_map.insert(
        None, // not an agent→server flow; mark with None for agent_id
        original_id.clone(),
        ctx.server_name.to_string(),
        protocol::METHOD_SAMPLING_CREATE_MESSAGE.to_string(),
    );

    ctx.sampling_state.active.insert(
        kernel_id.clone(),
        SamplingCall {
            agent_id: active.agent_id,
            originating_server: ctx.server_name.to_string(),
            parent_request_id: active.kernel_id.clone(),
            estimated_tokens: estimated,
        },
    );

    let forwarded = Request {
        jsonrpc: "2.0".into(),
        id: kernel_id.clone(),
        method: request.method.clone(),
        params: Some(params),
    };

    let writer = match ctx.agent_writers.get_mut(&active.agent_id) {
        Some(w) => w,
        None => {
            ctx.id_map.remove(&kernel_id);
            ctx.sampling_state.active.remove(&kernel_id);
            budget::reconcile(
                ctx.sampling_state,
                active.agent_id,
                ctx.server_name,
                estimated,
                0,
            );
            reject_to_server(
                original_id,
                SamplingReject::Internal("agent writer missing".into()),
                ctx,
            )
            .await;
            return;
        }
    };

    if let Err(e) = writer.write_message(&Message::Request(forwarded)).await {
        warn!(
            server = %ctx.server_name,
            agent_id = active.agent_id,
            error = %e,
            "failed to forward sampling request"
        );
        ctx.id_map.remove(&kernel_id);
        ctx.sampling_state.active.remove(&kernel_id);
        budget::reconcile(
            ctx.sampling_state,
            active.agent_id,
            ctx.server_name,
            estimated,
            0,
        );
        reject_to_server(
            original_id,
            SamplingReject::Internal("agent write failed".into()),
            ctx,
        )
        .await;
        return;
    }

    info!(
        server = %ctx.server_name,
        agent_id = active.agent_id,
        tool = %active.tool_name,
        round = round,
        estimated_tokens = estimated,
        "sampling request forwarded to agent"
    );

    // Mirror request.method for suppress-unused warning.
    let _ = request.method;
}

/// Send an error response back to the originating server in place of the
/// sampling request it tried to make.
async fn reject_to_server<'a>(
    original_id: RequestId,
    reject: SamplingReject,
    ctx: &mut SamplingContext<'a>,
) {
    warn!(
        server = %ctx.server_name,
        reason = ?reject,
        "sampling request rejected"
    );

    let response = Response::error(
        original_id,
        RpcError {
            code: reject.error_code(),
            message: reject.error_message().to_string(),
            data: None,
        },
    );

    if let Some(writer) = ctx.server_writers.get_mut(ctx.server_name) {
        if let Err(e) = writer.write_message(&Message::Response(response)).await {
            warn!(
                server = %ctx.server_name,
                error = %e,
                "failed to send sampling reject response"
            );
        }
    }
}

/// Handle an agent's response to a forwarded `sampling/createMessage`.
///
/// Reconciles budgets, validates any tool_use content, and forwards the
/// response back to the originating server.
pub async fn handle_sampling_response(
    response: Response,
    agent_id: u64,
    kernel: &Arc<Mutex<crate::Kernel>>,
) {
    let mut k = kernel.lock().await;
    let k = &mut *k;

    let Some(response_id) = response.id.clone() else {
        debug!(agent_id = agent_id, "agent response has a null id");
        return;
    };

    // Look up and remove the pending mapping.
    let pending = match k.id_map.remove(&response_id) {
        Some(p) if p.method == protocol::METHOD_SAMPLING_CREATE_MESSAGE => p,
        Some(other) => {
            warn!(
                agent_id = agent_id,
                method = %other.method,
                "agent response matched a non-sampling pending request — ignoring"
            );
            return;
        }
        None => {
            debug!(
                agent_id = agent_id,
                id = %response_id,
                "agent response has no pending sampling entry"
            );
            return;
        }
    };

    // Pull the sampling call out of state.
    let call = match k.sampling_state.active.remove(&response_id) {
        Some(c) => c,
        None => {
            warn!(
                agent_id = agent_id,
                "sampling state missing active entry for pending response"
            );
            return;
        }
    };

    // Reconcile budgets from the usage report, if any.
    let actual_tokens = response
        .result
        .as_ref()
        .and_then(|r| r.get("usage"))
        .and_then(budget::extract_usage_tokens)
        .unwrap_or(call.estimated_tokens);
    budget::reconcile(
        &mut k.sampling_state,
        agent_id,
        &call.originating_server,
        call.estimated_tokens,
        actual_tokens,
    );

    // Validate any tool_use entries in the content — cross-service use is
    // a hard reject, we send an error response to the server instead.
    if let Some(result) = response.result.as_ref() {
        if !validate_tool_use(result, &call.originating_server, &k.routing_table) {
            warn!(
                agent_id = agent_id,
                server = %call.originating_server,
                "sampling response contained cross-service tool_use — rejecting"
            );
            let err_response = Response::error(
                pending.original_id.clone(),
                RpcError::invalid_request(
                    "sampling response contained tools outside originating server",
                ),
            );
            if let Some(writer) = k.server_writers.get_mut(&call.originating_server) {
                let _ = writer.write_message(&Message::Response(err_response)).await;
            }
            return;
        }
    }

    // Rewrite ID back to the server's original and forward.
    let forwarded = Response {
        id: Some(pending.original_id),
        ..response
    };

    if let Some(writer) = k.server_writers.get_mut(&call.originating_server) {
        if let Err(e) = writer.write_message(&Message::Response(forwarded)).await {
            warn!(
                server = %call.originating_server,
                error = %e,
                "failed to forward sampling response to server"
            );
        }
    } else {
        warn!(
            server = %call.originating_server,
            "server writer missing for sampling response"
        );
    }
}

/// Verify every `tool_use` content block references a tool owned by
/// `originating_server`. Returns true when safe.
fn validate_tool_use(result: &Value, originating_server: &str, routing: &RoutingTable) -> bool {
    let content = match result.get("content").and_then(|c| c.as_array()) {
        Some(c) => c,
        None => return true,
    };

    for block in content {
        if block.get("type").and_then(|t| t.as_str()) != Some("tool_use") {
            continue;
        }
        let name = match block.get("name").and_then(|n| n.as_str()) {
            Some(n) => n,
            None => return false, // malformed tool_use
        };

        // Accept both bare and namespaced forms.
        let (ns, bare) = match name.split_once('/') {
            Some((ns, bare)) => (Some(ns), bare),
            None => (None, name),
        };

        if let Some(ns) = ns {
            if ns != originating_server {
                return false;
            }
        }

        let has_tool = routing
            .tools_for_server(originating_server)
            .into_iter()
            .any(|t| t.name == bare);
        if !has_tool {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_profile(server: &str) -> SamplingProfile {
        serde_json::from_value(json!({
            "server": server,
            "ring": 1,
            "sampling_enabled": true,
            "tools_with_sampling": {"analyze": {"max_tokens": 2000, "max_rounds": 3}},
            "tools_without_sampling": [],
            "limits": {"max_tokens_per_call": 2000, "max_rounds_per_invocation": 3},
            "confirmation": {"required": true, "first_only": false},
            "content_policy": {
                "system_prompt_allowed": true,
                "max_message_chars": 1000,
                "heuristic_inspection": false
            }
        }))
        .unwrap()
    }

    fn make_routing() -> RoutingTable {
        let mut r = RoutingTable::new("/".into());
        r.register_tools("postgres", vec![json!({"name": "analyze"})]);
        r
    }

    #[test]
    fn validate_tool_use_accepts_own_tools() {
        let r = make_routing();
        let result = json!({
            "content": [
                {"type": "text", "text": "hi"},
                {"type": "tool_use", "name": "analyze"}
            ]
        });
        assert!(validate_tool_use(&result, "postgres", &r));
    }

    #[test]
    fn validate_tool_use_rejects_cross_service() {
        let r = make_routing();
        let result = json!({
            "content": [{"type": "tool_use", "name": "slack/post_message"}]
        });
        assert!(!validate_tool_use(&result, "postgres", &r));
    }

    #[test]
    fn validate_tool_use_rejects_unknown_tool() {
        let r = make_routing();
        let result = json!({
            "content": [{"type": "tool_use", "name": "drop_table"}]
        });
        assert!(!validate_tool_use(&result, "postgres", &r));
    }

    #[test]
    fn validate_tool_use_ignores_text_blocks() {
        let r = make_routing();
        let result = json!({
            "content": [{"type": "text", "text": "nothing to see"}]
        });
        assert!(validate_tool_use(&result, "postgres", &r));
    }

    // Basic existence / linkage test — the full pipeline integration tests
    // live in main.rs boot path and require a real Kernel.
    #[test]
    fn profile_accessors_linked_up() {
        let p = make_profile("postgres");
        assert_eq!(p.tool_max_tokens("analyze"), Some(2000));
        assert_eq!(p.tool_max_rounds("analyze"), Some(3));
        assert!(p.confirmation_required());
    }
}
