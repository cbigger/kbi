# ADR-0035: Phase 3 plan decisions (identity and permissions)

Date: 2026-11-17
Status: Proposed
Source: docs/plans/phase-3-plan.md, "Design calls" (approved by root); recorded as an ADR at root's instruction that every decision gets one (docs/plans/README.md, item 5)

## Context

Phase 3 made permission changes made with ordinary Linux tools take effect while agents are connected (ADR-0009 d12; ADR-0025 d3). Its plan put seven design calls to root. The decisions made in each section are in ADR-0036 to ADR-0039.

## Decision

1. **Refresh is per account, not per connection.** All of an account's connections are one agent (ADR-0014 d6) and share one lookup.
2. **One refresh timer,** running while any agent is connected, rather than one per account.
3. **A failed lookup during a refresh keeps the current permissions,** and is retried on the next cycle. A transient NSS failure therefore does not disconnect every agent, and any revocation applies as soon as the lookup works again. A connect still fails closed.
4. **Revoking exec cancels gated calls.** The kernel's part, cancellation, is built in Phase 3. Terminating the processes is core-fs's response to the cancellation, built with `execute_command` in Phase 5.
5. **Lost-server failures are permission errors** (-32003), so an agent can tell a revocation from an outage.
6. **Removal means the UID has no passwd entry any more.** An account that never had one was already limited at connect: no username and no groups (ADR-0033 d10).
7. **The live checks cover re-resolution, `list_changed` and removal.** Closing a session to a lost server needs a server the agent can lose and that actually runs. Until installed servers exist (Phases 4 and 7), that is covered by router tests only.

## Consequences

- Permission changes reach connected agents within one refresh interval, at one lookup per account per cycle.
- An NSS outage does not cascade into disconnecting agents, and does not lose a revocation.

## Alternatives considered

Design calls 1 to 3 each name the alternative they replace: per-connection refresh, a timer per account, and disconnecting on a failed refresh lookup. The plan recorded no others.
