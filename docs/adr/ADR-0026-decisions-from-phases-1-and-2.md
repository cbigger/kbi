# ADR-0026: Decisions made while implementing Phases 1 and 2

Date: 2026-11-10
Status: Proposed
Amends: ADR-0007 d9 (the session listings are fetched on); ADR-0013 d6 (which names carry `dev.kbi/originalName`); ADR-0017 d11 (what `kbi server reset` does); docs/plans/phase-1-plan.md decision 4 (socket paths for tests)
Source: the implementation of Phases 1 and 2 (docs/plans/phase-1-plan.md, docs/plans/phase-2-plan.md)

## Context

Implementing the kernel, `kbi connect` and a first core-fs led to four choices that change or narrow the wording of earlier decisions. Under `docs/adr/README.md`, each needs a record. Smaller details that fill gaps without changing a decision are listed in register section 26.

## Decision

1. **`kbi server reset` also starts the socket.** It runs `systemctl reset-failed` on the server's socket and service, then `systemctl start` on the socket. A socket-activated server that hits its start limit leaves its socket unit failed and no longer listening. Clearing the failure alone leaves the server unreachable while the command reports success. Per-agent servers take `--agent <user>`. Root may still run `systemctl` directly.
2. **Listings are fetched over the session of the agent that needs them, for every server, including Ring 0 servers.** That session has the same target, revision check and failure handling as the agent's own requests. A `list_changed` is refreshed over the session it arrived on (ADR-0007 d9's one refresh per server). Control sessions are used only where no agent session exists: the install-time cache fill (ADR-0015 d3, d9), built in Phase 7.
3. **`dev.kbi/originalName` is carried only by names that were mapped** (ADR-0013 d3). A name that passes through unchanged is its own original, so repeating it would only add to the client's context (ADR-0019 d1). `list_namespace_tools` gives the original name of every tool.
4. **There is no development or non-systemd running mode.** The kernel always takes its sockets from systemd, uses the fixed `/run/kbi` layout (ADR-0011), and has no flag or environment variable to change either. `kbi connect` has no socket override. The kernel's driver takes its listener and socket root as parameters, so only the test suite runs it on temporary paths. This replaces the `--run-dir` and `KBI_RUN_DIR` proposal in the Phase 1 plan. Live-host checks of a phase run the real units in a disposable VM (ADR-0025 d2).

## Consequences

- The reset hint in the kernel's failure messages always makes the server reachable again.
- No session exists only to fetch listings while an agent is using the server.
- Tool and prompt listings stay small. Clients that need every original name use `list_namespace_tools`.
- Documentation and later phases never describe a way to run KBI outside systemd. A test that needs one builds it from the driver's parameters.
