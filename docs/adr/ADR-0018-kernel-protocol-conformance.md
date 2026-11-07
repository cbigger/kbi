# ADR-0018: Kernel protocol conformance and honest configuration

Date: 2026-11-05
Status: Proposed
Amends: ADR-0004 decision 6 and ADR-0013 decision 11 (duplicate tool names), ADR-0007 decision 11 (task metadata rule inactive until tasks are supported), ADR-0013 (lookup-based tool-use validation), ADR-0015 decision 2 (paged listing fetch); architecture.md Revision 2 sections 5 (sampling profile fields), 6 (kernel.toml) and 11 (pipeline)
Source: kernel defects in audit Part 1.3 (kbi-audit-2026-10-20.md). Resolves the protocol version skew open item in ADR-0007.

## Context

Several kernel defects survive the redesigns in ADR-0007 to ADR-0017:

- **Resources and prompts are not wired up.** `register_resources` and `register_prompts` in `router/table.rs` are never called. `resources/list` and `prompts/list` return empty lists, and `resources/read` and `prompts/get` always fail. Re-fetching after `resources/list_changed` is unimplemented (`main.rs:441`). The kernel nevertheless advertises `resources` (with `subscribe` and `listChanged`) and `prompts.listChanged` to agents (`mcp/capabilities.rs`).
- **Pagination is ignored.** The kernel ignores `nextCursor` when fetching listings from servers, so any listing longer than one page is silently truncated.
- **Null-ID error responses break connections.** JSON-RPC error responses to unparseable requests carry `"id": null`. The kernel's `RequestId` type has no null variant (`jsonrpc/types.rs`), so such a response from a server breaks the kernel's connection to it.
- **Sampling profile fields are generated but not enforced.** Policy writes `tool_use_policy.allowed_in_response`, `limits.max_concurrent` and `content_policy.heuristic_inspection` into profiles, and the kernel reads none of them. `heuristic_inspection` is set only for Ring 2, whose profiles disable sampling anyway, so it can never take effect. A reader of a profile would believe protections exist that do not.
- **Tool-use validation splits on a slash.** It is hardcoded in `sampling/tool_filter.rs` and `sampling/relay.rs`, and the kernel's default separator in `config.rs` is still `/` rather than ADR-0004's `__`. Once the wire format changes, every legitimate tool-use block in a sampling request is rejected.
- **The server's chosen protocol revision is ignored.** The kernel always answers `initialize` with `2025-11-25` and disregards the revision a server returns. For remote servers this breaks the `MCP-Protocol-Version` HTTP header that MCP has required since 2025-06-18: a server that negotiated an older revision may reject every request after `initialize`.
- **Same-UID access is undocumented.** `main.rs` grants every server to a peer whose UID equals the kernel's own. Nothing documents this.
- **Configuration does nothing or is hardcoded.** `tool_collision`, the `[security]` and `[tasks]` tables, `dbus_address` and `pid_file` are parsed but never used. The sampling profile and tier file paths are hardcoded (`main.rs:132,138`).

## Decision

### Capabilities match implementation

1. The kernel advertises to agents and servers only capabilities it implements. A test enumerates every advertised capability and checks that a handler exists for each.
2. Resources and prompts are implemented in Phase 1:
   - aggregated `resources/list`, `resources/templates/list` and `prompts/list`, served from live listings or the ADR-0015 cache;
   - `resources/read` and `prompts/get` routed through the ADR-0013 URI and name mapping;
   - `resources/subscribe` and `resources/unsubscribe` per session (ADR-0007 decision 19);
   - re-fetching and fan-out after `resources/list_changed` and `prompts/list_changed`.
3. MCP tasks are deferred, and the `tasks` capability is not advertised until they are implemented. The task-metadata attribution rule in ADR-0007 decision 11 has no effect until then.

### Pagination

4. When fetching any listing from a server, the kernel follows `nextCursor` until the listing is complete. Caps apply (proposal: 100 pages and 10 000 entries per listing). Reaching a cap stops the fetch, keeps the entries received so far, and is logged and shown in `kbi status`.
5. Aggregated listings to agents are returned as a single page without a cursor. Message size is bounded by `max_message_bytes` (ADR-0017).

### Null-ID responses

6. JSON-RPC responses carry an optional ID. A null-ID error response from a server cannot be matched to a request. It is logged, audited and dropped, and the connection stays open. The kernel sends null-ID errors itself for unparseable agent input (ADR-0017 decision 2).

### Sampling profile fields

7. `tool_use_policy.allowed_in_response` is enforced. When false, a sampling request containing `tool_use` blocks is rejected.
8. `limits.max_concurrent` is enforced per agent and server (ADR-0007 decision 20).
9. `content_policy.heuristic_inspection` is removed from the profile schema and from policy's generator until content inspection has a design.
10. Every field in the sampling profile schema has an enforcement test. A field without one is not shipped.
11. Tool-use validation looks up tool names in the routing table, including mapped names (ADR-0013). It never splits on a hardcoded separator. The kernel's default separator becomes `__`.

### Configuration

12. Unused keys are removed from the kernel.toml schema: `tool_collision`, `[security]`, `[tasks]`, `dbus_address` and `pid_file`. Duplicate tool or prompt names within a single server are handled by fixed behaviour, not a setting: the first entry in the server's listing wins, and the duplicates are reported in the audit log and by `kbi doctor`. Every file path the kernel reads comes from kernel.toml, with defaults matching the filesystem layout.
13. Unknown keys in kernel.toml produce a logged warning at startup, not a failure. `kbi doctor` also reports them.

### Protocol revision on server sessions

14. When the kernel opens a session to a server, it requests the MCP revision it supports (`2025-11-25`) and reads the revision the server returns in its `initialize` result.
    - If the kernel supports that revision, the kernel records it as the session's revision. The shim uses the recorded revision for the `MCP-Protocol-Version` header on every HTTP request after `initialize`.
    - If the kernel does not support it, the kernel closes that session. It reports the reason, naming both revisions, in `kbi status` and in the error returned to the agent whose request needed the session.
15. On agent connections, the kernel answers `initialize` with the revision it supports, as MCP allows. A client that cannot use it disconnects. The kernel supports a single revision for now. Supporting older revisions on either side is a later feature, added only when a real client or server needs it.

### Same-UID access

16. A peer whose UID equals the kernel's own UID receives access to every server. On an installed system the kernel runs as `kbi-kernel`, and only root can run processes as that user. In a development setup the kernel runs as the developer's own account. In both cases the beneficiary already controls the kernel, which matches ordinary Linux expectations.

    This is intended behaviour, not a setting. It is documented in the architecture document's identity and permissions sections and in the security model documentation. Such connections are audited like any other.

## Consequences

- Servers that negotiate an unsupported MCP revision fail visibly, with a reason, instead of misbehaving. Remote servers receive the correct `MCP-Protocol-Version` header.
- Agents can use servers' resources and prompts, including SKILL.md as an ordinary resource.
- Complete listings from servers of any size, within the caps.
- Every sampling profile field does what it says.
- A hand-edited kernel.toml with an old or mistyped key still boots, and the problem is reported.
- Phase 1 grows to include resources, prompts and pagination.

## Alternatives considered

- **Stop advertising resources and prompts until a later phase.** Rejected. ADR-0007, ADR-0013 and ADR-0015 already define the behaviour, and servers that depend on resources would be only partly usable.
- **Kernel-side pagination to agents with stateless cursors.** Rejected for now. Tiering keeps aggregated listings small, and cursors go stale whenever listings change. It can be revisited if a real setup needs it.
- **Fail startup on unknown kernel.toml keys.** Rejected. It catches typos, but a bad edit would take the platform down.
- **Implement heuristic content inspection now.** Rejected. There is no design for what it would inspect or how it would decide.
- **Negotiate a set of supported revisions on both sides now.** Rejected for now. A single revision with correct server-side handling covers current needs, and a set can be added when a real peer requires it.
- **Remove same-UID access, or put it behind a setting.** Rejected. Only a user who already controls the kernel benefits, and a setting would add configuration most users would not understand.
