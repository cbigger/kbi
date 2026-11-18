# ADR-0037: Decisions made while implementing Phase 3 section 2 (applying a change)

Date: 2026-11-17
Status: Proposed
Source: docs/plans/phase-3-plan.md, section 2 and its decisions log (commit `98b9e73`), and register section 26 items 30 and 31; recorded as an ADR at root's instruction that every decision gets one (docs/plans/README.md, item 5)

## Context

Section 2 made the router apply an account's new permissions when a refresh returns them (ADR-0009 d12; ADR-0035 d4, d5).

## Decision

### From the plan

1. **Lost servers.** The account's sessions to them are closed. Requests in flight fail with -32003 "access to server X was revoked", rather than "unavailable". Subscriptions on those sessions end with them.
2. **Revoked exec.** In-flight `write_file` and `execute_command` calls are cancelled: core-fs is sent `notifications/cancelled`, and the agent gets -32003. From Phase 5, core-fs terminates the cancelled command's processes.
3. **A changed username** (the same UID, renamed) closes the account's per-agent sessions, whose socket paths are named by user.
4. **Gained servers or exec** need no action beyond telling agents.
5. **Telling agents.** Any change sends `tools`, `prompts` and `resources` `list_changed` to the account's initialized connections. KBI instructions stay as sent at `initialize`; `list_namespace_tools` without arguments shows the current namespaces (ADR-0019 d7).
6. **Audit.** A `permissions-changed` record names the account, the servers gained and lost, and the change in exec.

### Made while building

7. **What counts as a change:** any difference in the account's permission set, that is, servers, exec, username or full access. An identical set after a refresh produces no audit record and no notifications.
8. **The audit record.** `permissions-changed` lists the servers gained and lost by group grant. Exec and the username are shown as `from` and `to`. Full access is not diffed: it follows the UID (root, or the kernel's own), which a refresh cannot change.
9. **Lost servers, in detail.**
   - Every session the account owns to a server it may no longer use is closed.
   - Requests in flight on those sessions fail with -32003, data "access to server X was revoked".
   - A listing fetch running on such a session fails; another agent's later request fetches it again.
   - A request waiting on that fetch gets its failure: -32603, data "access revoked".
10. **A renamed account.** Per-agent sessions whose user is not the new username are closed. Their requests fail with -32603 "the account was renamed", which is not a permission error, because access was not revoked. The next call opens the instance under the new name.
11. **Revoked exec, in detail.**
    - Calls are marked exec-gated when they are routed, by the compiled-in gate.
    - On revocation, the account's gated calls are cancelled in the order they were issued. A queued call is removed unsent. A sent call is followed by `notifications/cancelled` with reason "exec was revoked", and its late reply is ignored.
    - The agent gets -32003, data "exec was revoked". Calls that are not gated continue.
12. **`list_changed`.** Any change sends all three kinds. Which kinds changed is not worked out, because servers, exec and username-keyed promotions can each affect any of them.
13. **A waiting `list_namespace_tools`** is checked against current permissions when its listing arrives. If access was lost meanwhile, the result is "unknown namespace". Waiting aggregated listings already filter when answered.
14. **Code structure:**
    - `Permissions::permits` and `Permissions::has_exec`, used by the connections' own checks too;
    - `end_session(session, reason, error)`, which idle release now uses as well;
    - `fail_session_requests_with`;
    - a shared `order_key` for kernel request IDs.

## Consequences

- An agent can tell a revocation (-32003) from an outage or a rename (-32603).
- A revoked namespace is never revealed by a request that was already waiting.
- Clients refetch all three listings on any permission change, which costs a little more than an exact diff and is never wrong.
