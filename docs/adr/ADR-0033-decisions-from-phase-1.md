# ADR-0033: Decisions made in Phase 1 (kernel core)

Date: 2026-11-17
Status: Proposed
Source: docs/plans/phase-1-plan.md ("Decisions needed", approved by root), and register section 26 items 17 to 22 and 27; recorded as an ADR at root's instruction that every decision gets one (docs/plans/README.md, item 5)

## Context

Phase 1 built the kernel as an I/O-free router with a driver (ADR-0017). Its plan had four decisions for root, and Phase 1 kept no per-section decisions log. The details filled in while building were added to register section 26 at the Phase 2 review (commit `a09249e`), as items 17 to 27, under one heading for Phases 1 and 2.

This ADR records Phase 1's plan decisions, and the register items whose topics Phase 1 built: routing, listings and names, meta-tools, resources, accounts and cancellation. The register does not say which phase each item came from, so this attribution is by topic. Items 23 to 26, the topics Phase 2 built, are in ADR-0034.

Two Phase 1 decisions that changed earlier ADRs are already in ADR-0026 and are not repeated here: which names carry `dev.kbi/originalName` (ADR-0026 d3), and no development or non-systemd running mode (ADR-0026 d4, which replaced the plan's decision 4).

## Decision

### The plan's decisions (root)

1. **The router is a state machine with no I/O,** `Router::handle(Input) -> Vec<Output>`, with an async driver around it.
   - Inputs are the only way anything reaches the router, and outputs the only way it affects anything.
   - The driver does the sockets, reader and writer tasks, server connections, NSS lookups, timers and the journal, and feeds results back as inputs.
   - Every security rule is therefore tested by feeding inputs and checking outputs, with no sockets and no timing. Audit records are outputs, emitted in decision order.
2. **The old kernel is rewritten in place.**
   - The JSON-RPC, protocol, peer-credential and journal modules are kept and fixed.
   - The sampling and D-Bus code is parked for later phases.
   - What the router replaces is deleted.
3. **Sampling, elicitation and roots are refused until Phase 11.** The kernel does not advertise them to servers, and refuses such requests with an error and an audit record. ADR-0007's rule, refuse what cannot be attributed, holds from the start.
4. **Socket paths:** replaced by ADR-0026 d4.

### Details filled in while building (register section 26)

5. **Hidden tools and prompts** are answered as unknown (-32602). The denial is audited with its reason. (Item 17.)
6. **Meta-tool errors.** An unknown namespace and a forbidden one give the same `isError` result, worded identically. An unreachable server gives the same -32603 error a `tools/call` gets. (Item 18.)
7. **Namespaces.** An agent's namespaces are its permitted servers that have no Tier 1 placement. `list_namespace_tools` with a namespace works for any permitted server. (Item 19.)
8. **Listings.**
   - A listing whose capability a server does not advertise is empty, and is not requested.
   - An empty `nextCursor` ends a listing. (Item 20.)
9. **Embedded resources** carry `dev.kbi/originalUri` on the inner `resource` object, next to the URI it describes. (Item 21.)
10. **Accounts.**
    - A peer UID with no passwd entry has no username and no groups, so it cannot use core-fs.
    - A failed group lookup refuses the connection, rather than granting nothing silently. (Item 22.)
11. **Server cancellations.** `notifications/cancelled` from a server is dropped and audited until servers can send requests to the kernel (Phase 11). (Item 27.)

## Consequences

- The kernel's behaviour is testable without systemd, sockets or timing, and its audit stream is ordered by construction.
- A client never sees sampling, elicitation or roots advertised before the kernel can attribute them.
- A hidden tool cannot be told apart from one that does not exist, and a forbidden namespace from an unknown one.

## Alternatives considered

The plan recorded its recommendations and the reasons for the router's shape (its "central design choice" section), but no rejected alternatives. None are invented here.
