# Phase 1 Plan: Kernel Core

Date: 2026-11-08
Status: Implemented. Decision 4 was replaced by ADR-0026 d4
References: architecture.md section 15 (Phase 1); ADR-0007, ADR-0013, ADR-0017, ADR-0018, ADR-0019

## Goal

A kernel that does the core job correctly and is structured for everything after it:

- **One router task** owns all state (ADR-0017).
- **Sessions** are per (agent, server) (ADR-0007).
- **Names and URIs** are mapped and rewritten everywhere MCP carries them (ADR-0013).
- **Listings:** tools, resources, templates and prompts are aggregated with full pagination (ADR-0018).
- **Protocol:** only implemented capabilities are advertised, the server's protocol revision is handled, and malformed input never kills a connection.
- **`kbi connect`** exists, so a real client can talk to it.

## The central design choice: a router with no I/O

The router is a plain state machine that does no I/O itself:

```
Router::handle(Input) -> Vec<Output>
```

- **Inputs** are the only way anything reaches the router. Examples:
  - an agent connected (with its peer credentials);
  - a message arrived on a connection;
  - a server session opened or closed;
  - a group lookup finished;
  - a timer fired.
- **Outputs** are the only way the router affects anything. Examples:
  - send this message on that connection;
  - open a session to that server;
  - close a connection;
  - write this audit record;
  - look up this account's groups;
  - start a timer.

An async **driver** around it does the real work: sockets, reader and writer tasks, connecting to servers, NSS lookups, timers, and the journal. It feeds results back as inputs.

Why this shape:

- **It is ADR-0017, made literal.** The router cannot block or do I/O, because it has no way to.
- **Deterministic tests.** Every security rule (permissions, session ownership, name mapping, URI rewriting, cancellation) is tested by feeding inputs and checking outputs, with no sockets and no timing.
- **One ordered audit stream** falls out naturally: audit records are outputs, emitted in decision order.

## What happens to the current code

| Current module | Fate |
|---|---|
| `jsonrpc/` (types, parser, serializer) | **Kept and fixed.** Responses get an optional ID (null-ID handling), and parse errors become error responses. |
| `mcp/protocol.rs` (method constants) | Kept. |
| `mcp/handshake.rs`, `capabilities.rs` | **Rewritten.** Handshakes become router logic, with capabilities limited to what is implemented and server revisions handled. |
| `router/table.rs`, `aggregator.rs`, `meta_tools.rs`, `namespace.rs` | **Rewritten** around `kbi-names`: wire-name mapping, collisions, duplicates, `kbi://` URIs, tiers and the exec gate. The current logic is a useful reference. |
| `router/id_map.rs` | **Rewritten.** Mappings are keyed by session and record the owning connection. |
| `security/peercred.rs` | Kept, moved under `permissions/`. The group lookup moves out of the router into the driver. |
| `socket/listener.rs` | Replaced by `kbi-server`'s `listen_fds`. |
| `socket/stream.rs`, `connector.rs` | Replaced by the driver's reader and writer tasks. |
| `sessions/`, `boot/`, `router/dispatch.rs`, `main.rs` | **Replaced** by the router and driver. The global `Arc<Mutex<Kernel>>` disappears. |
| `notifications/*` | Folded into the router. Progress, cancellation, subscriptions and `list_changed` become session-owned by construction. |
| `sampling/*` | **Parked for Phase 11.** The profile type, content checks and budgets stay compiled with a module-scoped `allow(dead_code)`. The old relay, validator and tool filter were built on the old router (and split names on a hardcoded separator, ADR-0018 d11), so they were removed. |
| `systemd/notify.rs`, `journal.rs` | Kept, used by the driver. |
| `systemd/dbus.rs`, `events.rs` | Parked for Phase 2 (failure reporting). |
| `config.rs`, `config/kernel.toml` | **Rewritten** to the Revision 3 schema. Unknown keys produce warnings, not errors (ADR-0018 d13). |
| `tasks/`, `elicitation/` placeholders | Stay as placeholders. |

Tests for replaced modules are replaced by router tests covering the same behaviour, plus more. The crate-wide `allow(dead_code)` from Phase 0 is removed.

## In scope

1. **I/O and framing.**
   - Reader tasks enforce the size limit and turn malformed or oversized input into an error response without closing the connection.
   - Writer tasks drain bounded queues; if one fills, only that connection is closed.
   - Driver skeleton and the Revision 3 configuration.
2. **Router core.**
   - Agent connections and the agent-side `initialize`.
   - Server sessions per (agent, server), plus kernel-only control sessions for listings.
   - Server-side `initialize` with revision checking (ADR-0018 d14).
   - Requests queued until a session is ready.
   - ID rewriting with ownership checks, and response routing.
   - `ping`.
   - Cancellation and progress, accepted only for the owning session (ADR-0007 d17).
   - Session loss failing only that session's requests (ADR-0007 d7).
3. **Names, listings and discovery.**
   - Listings fetched page by page, within the caps (ADR-0018 d4).
   - Per-server wire-name mapping: passthrough, mapped, collision suffix, duplicates first-wins (ADR-0013, ADR-0018 d12).
   - Per-agent aggregation with tiers, hide lists and the compiled-in exec gate.
   - `list_namespace_tools` (namespace optional) and `read_skill` (ADR-0019 d7, d8).
   - The kernel's fallback KBI instructions (ADR-0019 d10). Agent-gateway arrives in Phase 6.
4. **Resources, prompts and completion.**
   - `resources/list`, `resources/templates/list`, `resources/read`, `prompts/list`, `prompts/get` and `completion/complete`.
   - URI rewriting in both directions, across every field ADR-0013 lists.
   - Subscriptions per session (ADR-0007 d19).
   - `list_changed` refresh and fan-out.
5. **Permissions (minimal).**
   - The driver looks up the peer's groups (`kbi-server-<name>`, `kbi-exec`) off the router.
   - Same-UID access (ADR-0018 d16).
   - Everything else waits for Phase 3: root agents, the control socket, revocation.
6. **`kbi connect`.** A new `cli` crate containing only the bridge for now (ADR-0014 d1).
7. **Tests.**
   - A router test harness.
   - An in-process integration test: a fake server built on `kbi-server`, the real kernel driver on temporary socket paths, and a client speaking through the bridge's relay code.

## Not in Phase 1

- **Sampling, elicitation and roots** (Phase 11). The kernel does not advertise them to servers, and refuses such requests with an error and an audit record. That keeps ADR-0007's "refuse what cannot be attributed" rule from day one.
- **Real systemd lifecycle** (Phase 2): socket activation of servers, idle release, the session cap, the on-disk listing cache, and failure reporting over D-Bus.
- **Per-agent core-fs routing** (Phase 5). The session target is modelled as `Shared(server)` or `PerAgent(server, user)` from the start, so it slots in later.
- **Agent-gateway profiles** (Phase 6) and **tasks** (Phase 13).

## Commit sequence

1. JSON-RPC fixes; the Revision 3 config with unknown-key warnings.
2. Router types and agent and server handshakes, with harness tests.
3. Request and response routing, cancellation, progress and session loss.
4. Listings, names, aggregation, tiers, meta-tools and instructions.
5. Resources, prompts, completion, subscriptions and `list_changed`.
6. The driver: listener, connector, reader and writer tasks, group lookup, audit, timers. Swap `main.rs` and delete the replaced modules.
7. `kbi connect`, and the end-to-end in-process test.

CI stays green at every commit.

## Decisions needed

Recorded in ADR-0033 (decisions 1 to 3) and ADR-0026 d4 (decision 4), with Phase 1's implementation details.

1. **Router style:** the no-I/O state machine with an async driver (recommended)?
2. **Old code:** rewrite in place, keeping and fixing the JSON-RPC, protocol, peercred and journal modules, parking the sampling and D-Bus code for later phases, and deleting what the router replaces?
3. **Sampling, elicitation and roots in Phase 1:** refuse and do not advertise until Phase 11 (recommended)?
4. **Socket paths for tests.** ADR-0011 fixes socket paths, and they are not in kernel.toml. There is no development or non-systemd running mode: the kernel always takes its sockets from systemd and uses `/run/kbi`. The driver takes its listener and socket root as parameters, so only the test suite runs it on temporary paths. (Revised in step 6; this replaces the earlier `--run-dir` and `KBI_RUN_DIR` proposal.)
