# ADR-0007: One MCP session per agent and server, and request attribution

Date: 2026-10-20
Status: Proposed
Superseded in part by: ADR-0017 (d8)
Amended by: ADR-0013 (d21); ADR-0014 (d10, d21, d22); ADR-0015 (d8, d9); ADR-0017 (d6, d7); ADR-0018 (d11); ADR-0026 (d9)
Supersedes: ADR-0001 decision 2 ("accepts one connection at a time") and the "Accept=yes" alternative rationale; ADR-0001 decisions 6 and 7 where they speak of "the connection" for a server
Amends: ADR-0003 decision 6 (routing table keying), ADR-0005 decisions 3 to 5 (shim session handling), architecture.md Revision 2 sections 5, 6, 10.1 and 11
Source: audit finding A1 (kbi-audit-2026-10-20.md), with related findings on relay response handling, progress spoofing, and budget keying

## Context

ADR-0001 gives the kernel exactly one connection to each shared server, and every agent's traffic is multiplexed over it. To the server there is one client, the kernel.

MCP lets a server send requests back to its client while it handles a request: `sampling/createMessage`, `elicitation/create`, and `roots/list`. In the 2025-11-25 specification these requests carry no reference to the request that caused them. On stdio-style framing (which KBI's socket framing copies) the only correlation is the session the request arrives on. Streamable HTTP provides a weaker form: requests related to a client request are sent on the response stream of the POST that carried it. Task-augmented calls carry `_meta["io.modelcontextprotocol/related-task"]`; nothing else does.

With all agents on one session, a server request that arrives while two agents have calls in flight has no attributable owner. The current code guesses. `kernel/src/sampling/validator.rs` (`find_active_tool_call`) picks the most recent pending `tools/call` to that server from any agent. The consequences:

- Cross-agent data exposure. Agent A's tool context is sampled through agent B's LLM, and B's user can be asked to answer an elicitation on A's behalf.
- Wrong tool checked. The sampling allow-list is per tool. A sampling request from a tool without sampling can be credited to a concurrent call of a tool with sampling and pass.
- Wrong accounting. Round limits and token budgets are charged to the wrong call and agent.
- Per-session protocol features cannot work. `roots/list` cannot describe one agent's roots, so the kernel returns an empty list. `logging/setLevel` from one agent applies to all. Any server-side session state (authentication context, working directory, caches) is shared by every agent.
- The kernel advertises `sampling` and `elicitation` to every server (`kernel/src/mcp/capabilities.rs`) regardless of what connected agents support, and then answers elicitation with method-not-found (`kernel/src/main.rs`, `handle_server_request`).

The same missing ownership appears in three further defects:

- `kernel/src/sampling/relay.rs`, `handle_sampling_response`, removes the ID mapping before checking the method and never checks that the responding agent is the one the request was sent to. Any agent can complete or discard another agent's pending relay.
- `kernel/src/notifications/progress.rs` resolves progress tokens globally, without checking which server sent the notification.
- Sampling budgets are keyed by connection number, so a reconnect resets them.

One session per agent fixes attribution to an agent but not to a call. One agent can have several calls in flight on the same session, and the per-tool allow-list, per-call round limit, and cancellation all need the specific call.

## Decision

The invariant: every message has an owning agent session and, where it matters, an owning request. A message that cannot be attributed is refused, never guessed.

### Sessions

1. For shared servers, the kernel opens a separate connection, and therefore a separate MCP session with its own initialize handshake, for each agent that uses the server. A session is keyed by (agent, server). Per-agent servers from ADR-0003 already satisfy this, with one instance per agent.
2. Native socket servers keep Accept=no and one process per server. The server accepts any number of connections on its listening descriptor and treats each as an independent MCP session. The KBI server helper crate implements this, so server authors write per-session handlers.
3. Stdio servers behind kbi-shim: the shim accepts multiple connections and starts one child per connection, because stdio servers are single-session. All children run in the unit's sandbox and cgroup, so the unit's resource limits cap the total. If a child exits, the shim closes that connection only. The shim exits when it has no connections left.
4. Remote and local HTTP servers behind kbi-shim: the shim holds one Streamable HTTP session (its own `Mcp-Session-Id`) per kernel connection.
5. Session cap. Each server has a maximum number of concurrent sessions: by default 4 for Ring 0 and Ring 1 and 2 for Ring 2, set in kernel.toml. The approval record may raise it for a server. When an agent needs a session and the cap is reached, the kernel closes the least recently used idle session of that server if there is one. Otherwise it queues the request until a slot frees or the connect timeout expires, then returns a JSON-RPC error to the agent.
6. Idle release applies per session. A session with no in-flight requests, active tasks, or subscriptions for the idle timeout is closed. A native server or shim exits when its last connection closes, and systemd reactivates it on the next connection. The per-server state machine from Revision 2 section 10.1 (disconnected, connecting, ready, draining) becomes per session. The server process has a separate running or not-running state derived from its sessions.
7. Connection loss is handled per session. The kernel fails that session's in-flight requests and relays, and the other sessions of the same server are unaffected. If the server process dies, every session sees end-of-file and each is handled the same way. Reconnection with backoff is per session and happens only when that agent next needs the server; there is no blanket reconnect.
8. Ring 0 servers (policy, registry, sampling, agent-gateway) are still started at boot. The kernel holds one control session to each. The control session does not count toward the cap, advertises no client capabilities, and so can never carry sampling, elicitation, or roots. It is used for health and listing refresh. Agent sessions to Ring 0 servers are opened on demand like any other.
9. Listings are server-wide. The kernel refreshes tool, prompt, and resource listings on the control session for Ring 0, or on the first agent session for other servers. It treats the result as valid for every session. Servers must not vary listings by session; per-agent visibility is enforced only by the kernel's filtering. A `list_changed` notification on any session triggers one refresh for the server.

### Capabilities per session

10. In each session's initialize request, the kernel advertises only what that session's agent can serve:
    - `sampling` if the agent declared sampling, or if fallback through the sampling server is configured and allowed for the server.
    - `elicitation` only if the agent declared elicitation.
    - `roots` (with `listChanged` if the agent declared it) only if the agent declared roots and the server's approval record permits roots forwarding.

    The kernel identifies itself in `clientInfo` as the KBI kernel and does not disclose the agent's identity to the server.

### Attributing server requests to a call

11. For each `sampling/createMessage` or `elicitation/create` from a server, the kernel determines the originating request on that session with the first rule that applies:
    1. Task metadata: `_meta["io.modelcontextprotocol/related-task"]` naming a task that is active on this session.
    2. KBI correlation extension: `_meta["dev.kbi/relatedRequestId"]` naming a kernel request ID that is pending on this session with method `tools/call`, `prompts/get`, or `resources/read`. Native servers echo the ID of the request they are handling. The KBI server helper crate does this automatically for sampling and elicitation issued inside a handler. For HTTP servers the shim adds the field itself: requests arriving on the response stream of a POST are attributed to that POST's request. Requests arriving on the standalone GET stream receive no field.
    3. Inference: exactly one such request is in flight on the session.

    If no rule applies, the kernel returns a JSON-RPC error to the server and writes an audit entry. A claimed ID or task that is not pending on this session is treated the same way.
12. The manifest gains `mcp.correlation`, with values `echo` or `none`; the default is `none`. Native KBI servers declare `echo`. HTTP servers behind the shim are treated as `echo`, because the shim supplies the field. Stdio servers are `none` unless they implement the extension.
13. Serialization for uncorrelated servers. If a server is `none` and its sampling profile enables sampling or elicitation for any tool, the kernel allows at most one in-flight request per session for that server and queues the rest. This makes rule 11.3 always applicable. The queue waits up to a configurable timeout (proposal: 60 seconds) before returning an error to the agent. Other agents' sessions are unaffected, so the cost is per-agent concurrency only.
14. Ring 2: the kernel ignores rules 11.1 and 11.2 for Ring 2 servers, treats every Ring 2 server as `none`, and applies the serialization in decision 13. Attribution at Ring 2 therefore never depends on server-supplied claims.
15. Echo is a correctness mechanism, not a security boundary. A dishonest Ring 0 or Ring 1 server can only misattribute among its own in-flight calls from the same agent. The security boundaries are the per-agent session, the agent-side approval of sampling and elicitation, and budgets keyed by agent identity.

### Ownership checks

16. Relayed requests. When the kernel relays a server request to an agent, the ID mapping records the session, the agent identity, and the originating request. A response from an agent is accepted only if it matches a mapping the kernel sent to that agent's connection with that method. A non-matching response is dropped and audited, and no mapping is removed.
17. Notifications from servers are accepted only for state owned by the session they arrive on:
    - `notifications/progress` only for progress tokens of requests pending on that session.
    - `notifications/cancelled` only for request IDs on that session.
    - `notifications/resources/updated` only for URIs that the session's agent subscribed to on that session.
    - `notifications/message` (logging) goes only to that session's agent.

    Anything else is dropped and audited.
18. Cancellation propagates. When an originating request completes, fails, or is cancelled, the kernel cancels any relayed sampling or elicitation attributed to it. It sends `notifications/cancelled` to the agent, and the server receives an error for its pending request.
19. Subscriptions are per session. The kernel forwards `resources/subscribe` on the subscribing agent's session. Reference counting is needed only within one session (the same agent subscribing twice). The global URI-to-agent-set map is replaced. A session with active subscriptions is not idle-released.
20. Budgets and rate limits are keyed by agent identity (the Unix user resolved from SO_PEERCRED) and server, not by connection. They therefore survive reconnects and idle release within the kernel's lifetime. Round counts stay per originating request. The sampling profile's `max_concurrent` applies per agent and server.

### What reaches the agent

21. Sampling and elicitation requests go only to the session's agent, after the existing profile checks: allow-list, rounds, budget, tool-use policy, and content policy. Elicitation uses the same per-tool declaration and ring defaults as sampling. Ring 2 is denied by default and needs an admin override. Elicitation therefore needs an entry in the generated profile (proposal: an `elicitation` block mirroring `tools_with_sampling`).
22. `roots/list` from a server is forwarded to the session's agent when decision 10 advertised roots. Otherwise the kernel answers with an empty list and does not advertise the capability. `notifications/roots/list_changed` from an agent is forwarded only to that agent's sessions.

### Configuration

23. kernel.toml `[connection]` gains:

    ```toml
    max_sessions_per_server = 4
    max_sessions_per_server_ring2 = 2
    serialized_queue_timeout_secs = 60
    ```

    The approval record gains `max_sessions` and `forward_roots`, which defaults to false. The manifest gains `mcp.correlation`.

## Consequences

- No message from one agent's work can reach another agent through a shared server. This holds by construction rather than by checks in the relay.
- Native servers must handle concurrent connections. Nobody has implemented the one-connection contract yet, so this costs nothing in existing code, and the helper crate absorbs it.
- Stdio servers cost one child process per active agent, up to the session cap, released when idle. Memory limits in the unit now cover all children together and may need raising for heavier servers.
- Throughput for stdio servers with sampling or elicitation tools, and for every Ring 2 server with them enabled, drops to one call at a time per agent.
- The kernel's routing state changes shape. Connections and ID maps are keyed by session. Progress, subscription, and budget tables are re-keyed as above. This touches:
  - `router/id_map.rs`: add a session ID, and an agent identity for relays.
  - `sampling/validator.rs`: replace `find_active_tool_call`.
  - `sampling/relay.rs`: ownership-checked response handling.
  - `notifications/progress.rs` and `notifications/resources.rs`.
  - `mcp/capabilities.rs`: per-session capabilities.
  - `main.rs`: elicitation and roots handling.
- The shim grows a connection loop and child-per-connection management. Its HTTP mode must track which POST stream each server request arrives on.
- Roots forwarding gives a server the agent's roots, which are paths in the agent's environment. This is why it requires approval.
- Implementation phases: session management belongs with Phase 5 (agent connection) and the connection lifecycle. Attribution and ownership checks belong with Phase 10 (sampling relay), which also takes on elicitation and roots. The shim changes belong in the shim's phase.

## Alternatives considered

- **One shared connection plus the correlation extension only.** Rejected. Stdio and remote servers cannot supply it, and it does nothing for roots, logging level, or per-session server state.
- **Accept=yes, one process and unit instance per connection.** Rejected as the default. It costs a cold start per agent, per-instance cgroups, and unit naming per session, and servers cannot share in-process state such as connection pools or caches. It is the strongest isolation available, though. A later ADR may offer it as an opt-in `instancing: per-session`, particularly for Ring 2.
- **Timing-based inference across agents (current code).** Rejected as unsound; see Context.
- **Refuse sampling and elicitation whenever more than one call is in flight, instead of serializing.** Rejected. Failures would depend on timing and appear intermittent to the agent.
- **Several single-flight sessions per agent for uncorrelated servers.** This would restore per-agent parallelism at the cost of more processes. It is deferred; it can be added later within the session cap without changing this ADR's invariant.

## Open items

- The sampling profile's `confirmation` block cannot be enforced by the kernel. MCP leaves human review of sampling to the client, and the current `_meta.kbi.confirmation_required` hint is non-standard and ignored by clients. Options are to drop the field, to treat it as a requirement that only agents declaring a KBI confirmation capability may serve sampling for that server, or to route such requests through the sampling server's own approval flow. This is to be decided with the sampling server design.
- Protocol version skew between agents and servers: resolved by ADR-0018 decisions 14 and 15. The kernel supports a single revision and closes server sessions that negotiate an unsupported one.
- Whether budgets should persist across kernel restarts.
- Whether the agent's identity should ever be disclosed to a server, for example through an approved `_meta` field, for servers that keep per-user state.

## Verification needed

- Streamable HTTP in MCP 2025-11-25: confirm that server requests related to a client request are sent only on that POST's response stream, and what the specification permits on the standalone GET stream. The shim's attribution in decision 11.2 depends on this.
- SDKs used for native servers (the Rust SDK first): confirm that the handler's request ID is available to code issuing sampling and elicitation, so the helper crate can attach `dev.kbi/relatedRequestId` automatically.
- Confirm that `_meta` keys with a reverse-DNS prefix (`dev.kbi/`) are the specification's sanctioned form for extension metadata, and that `io.modelcontextprotocol/related-task` is the exact key name for task association.
- Target agent clients: check which declare `roots`, `elicitation`, and `sampling`, to set expectations for decision 10.
- Measure memory per child for representative stdio servers to set default unit memory limits under the session cap.
