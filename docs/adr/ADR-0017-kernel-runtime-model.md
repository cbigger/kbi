# ADR-0017: Kernel runtime: single router task, lazy system servers, and failure reporting

Date: 2026-11-05
Status: Proposed
Amended by: ADR-0019 (d9); ADR-0021 (d9); ADR-0026 (d11)
Supersedes: The boot sequence in architecture.md Revision 2 section 10 (eager system servers, steps 3 to 8, and boot failure when any system server fails); ADR-0006 decision 3 (eager system servers); ADR-0007 decision 8 (control sessions opened at boot); the `Arc<Mutex<Kernel>>` state model in `kernel/src/main.rs`
Amends: ADR-0003 decision 7, ADR-0007 decisions 6 and 7, Revision 2 sections 3.2 (kernel unit), 10.1, 11 and 13 (Phase 1)
Source: audit findings D3, D5 and D6, and the malformed-line defect in Part 1.3 (kbi-audit-2026-10-20.md)

## Context

**Boot fails if any system server fails (D3).** The kernel will not start unless policy, registry, sampling and agent-gateway all start. A misconfigured LLM provider in the sampling server therefore takes down the whole platform. After the preceding ADRs, the kernel needs none of these servers to route traffic:

- policy and registry are used only by the CLI during install (ADR-0010);
- agent-gateway supplies tier placement and system prompts, while the kernel resolves groups itself (ADR-0009);
- sampling is needed only for fallback sampling and the token ledger.

**Crash-looping servers stay failed (D5).** ADR-0007 already reconnects only on demand. A server that keeps crashing still hits systemd's start limit. Its service and socket then enter the failed state, and every connection is refused until `systemctl reset-failed` is run. Agents receive a generic connection error, and no KBI command covers the reset.

**One stuck peer freezes the kernel (D6).** All kernel state is behind one `Arc<Mutex<Kernel>>`, and the code holds the lock while awaiting socket writes, for example when forwarding responses to agents. The sequence is:

1. A peer stops reading. This can be a hung bridge, a sub-agent or a server, and does not require root.
2. Its socket buffer fills.
3. The next write to it blocks while holding the lock.
4. Every other connection stalls, including revocation notices.

In addition, a malformed line currently tears down the whole connection.

KBI serves one agent account and its sub-agents, with a modest number of servers. Throughput is not the constraint. What matters is that a single peer cannot stall the kernel, and that the kernel's decisions are easy to review and audit.

## Decision

### Single router task

1. All kernel state is owned by one router task. This includes:
   - the routing table and listing caches (ADR-0015);
   - sessions, ID maps, progress tokens and subscriptions;
   - permissions and tiers;
   - sampling profiles and budgets;
   - connection state.

   No mutex guards kernel state. The router processes one input at a time from a single inbox.
2. Each connection has a reader task and a writer task. This covers agents, servers, the kbi-apply control socket and system servers.
   - **Readers** read newline-delimited messages and enforce a maximum message size, configurable in kernel.toml as `max_message_bytes` (proposal: 16 MiB). They parse JSON-RPC and send `(connection, message)` to the router inbox.
   - **A malformed message** receives a JSON-RPC parse error, where a response is possible, and is dropped. The connection stays open.
   - **An oversized message** is drained to the next newline and refused in the same way.
   - **Writers** drain a bounded per-connection queue to the socket (proposal: 1024 messages).
3. The router never performs I/O and never waits on a socket. Outgoing messages are placed on writer queues without blocking. If a connection's queue is full, the router closes that connection, fails its in-flight requests per ADR-0007 decision 7, and writes an audit record. No other connection is affected.
4. Work that may block runs outside the router and returns its result to the inbox as a message:
   - NSS group lookups (ADR-0009 decision 9), which may block on directory services;
   - reading sampling profiles and listing caches;
   - systemd D-Bus queries.

   Timers are delivered the same way: idle release, connect timeouts, queue timeouts and the permission cache fallback.
5. The router emits an audit record for every security decision:
   - allowed and denied routing;
   - sampling and elicitation relays and refusals;
   - permission changes and revocations;
   - connection closures.

   Because the router is serial, the audit stream records decisions in the exact order they were made. Audit records go to the journal through a dedicated queue. This is the one place the router waits: if the audit queue is full, the router pauses until it drains, because losing audit records is worse than a short pause.
6. The router's logic is a function from input message and state to output messages and audit records. It is tested deterministically by feeding message sequences and asserting the outputs, with no sockets or timing involved. The test suite covers:
   - attribution and ownership (ADR-0007);
   - revocation (ADR-0009);
   - name mapping and URI rewriting (ADR-0013);
   - listings (ADR-0015).

### Lazy, optional system servers

7. Policy, registry, sampling and agent-gateway are socket-activated and connected on first need, like installed servers. The kernel unit uses `Wants=` and `After=` on their sockets instead of `Requires=`. No system server is required for the kernel to start or to route traffic. The kernel signals readiness (`READY=1`) once its own sockets are open and its state is loaded.
8. ADR-0007's control session to a system server is opened when the kernel first needs it, not at boot, and is idle-released like any other session.
9. When a system server is unavailable, the kernel degrades:
   - **agent-gateway down:** default tiers from `tiers.yaml` and a plain system prompt listing permitted namespaces;
   - **sampling down:** fallback sampling and the token ledger are unavailable, and sampling requests that would need them return an error;
   - **policy or registry down:** install-time CLI operations fail with a clear error; routing is unaffected.

   Each case is shown in `kbi status`. The kernel retries the next time the server is needed.

### Failure reporting

10. When a connection to a server fails, the kernel asks systemd (read-only, over D-Bus, unprivileged) for the state of the server's socket and service. It returns an error to the agent that names the cause, for example: "server postgres failed: start limit reached; run `kbi server reset postgres`". `kbi status` shows the same state.
11. `kbi server reset <name>` runs `systemctl reset-failed` on the server's socket and service units. This is a convenience; root may run `systemctl` directly.

## Consequences

- No single peer can stall the kernel. A stuck connection costs only that connection.
- Every security decision is made in one place, in one order, and is tested without concurrency.
- The kernel starts even when system servers are broken, and the cause is visible in `kbi status` rather than in a failed boot.
- On a desktop, system servers run only when used.
- `kernel/src/main.rs` is restructured. The existing handlers become router functions, and the socket modules become reader and writer tasks. This belongs in Phase 1, together with the other kernel defects that survive the redesign: missing pagination, and resources and prompts that are never registered.
- kernel.toml gains `max_message_bytes` and a writer queue size.

## Alternatives considered

- **Keep the mutex and move socket writes outside it.** Rejected. It fixes the freeze, but nothing structural prevents awaits from returning under the lock, and state access stays spread across handlers, which makes review and audit harder.
- **Shard state across per-session tasks.** Rejected. It adds concurrency inside the security logic without a benefit at KBI's scale, and it weakens the single ordered audit stream.
- **Block on a full writer queue instead of closing the connection.** Rejected. It reintroduces the stall.
- **Keep system servers eager and required.** Rejected. No routing function depends on them, and one broken server should not prevent boot.

## Verification needed

- Measure router latency per message with realistic message sizes, including large embedded resources and URI rewriting, to confirm that a single task is not a bottleneck at the expected scale.
- Confirm that `Wants=` on system sockets with `Type=notify` gives the intended boot ordering on the target systemd version.
- Choose `max_message_bytes` from real tool results, for example large file reads and embedded resources, so legitimate traffic is not refused.
