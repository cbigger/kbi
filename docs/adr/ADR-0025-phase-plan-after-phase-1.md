# ADR-0025: The phase plan after Phase 1

Date: 2026-11-09
Status: Proposed
Amends: the implementation phases in architecture.md Revision 3 section 15 and decision register section 23
Source: review of the Revision 3 plan after Phase 1 was completed

## Context

Phase 1 built the kernel as an I/O-free router with a driver (ADR-0017). Much of the work later phases planned for the kernel is router logic, so it was built and tested in Phase 1:

- **From Phase 2:** the kernel as `Type=notify`, and the audit stream to the journal.
- **From Phase 3:**
  - peer credentials, and the NSS group lookup outside the router;
  - root agents and same-UID access;
  - several connections per agent.
- **From Phase 6, the kernel side:**
  - the meta-tools, `list_namespace_tools` without arguments, and `read_skill` with the server's own instructions;
  - the fallback KBI instructions;
  - tiers and hide lists, through the shared `kbi-tiers` crate.
- **From Phase 10:**
  - progress and cancellation;
  - per-session subscriptions;
  - `list_changed` refresh and fan-out for every listing type;
  - ownership checks on server notifications.
- **From Phase 5, the kernel side:** routing to the per-agent core-fs socket, and the compiled-in exec gate.

The review also found three problems with the remaining plan:

- **Phase 3 depends on Phase 4.** Phase 3 includes the kernel control socket, which carries kbi-apply's notifications, but kbi-apply is built in Phase 4.
- **Platform install has no phase.** The platform install step is referred to throughout:
  - system accounts and runtime directories;
  - the account back end and `home_base`;
  - the same-filesystem check for quarantine and packages (ADR-0010);
  - the systemd-resolved requirement (ADR-0024).

  No phase builds it.
- **Phase 10 is almost empty.** Only server logging and the cancellation of relayed requests remain.

## Decision

1. **Phase numbers are kept.** Merged phases keep their number with a pointer, so existing references stay valid.
2. **Phase 2 (first end-to-end path) keeps its milestone on a live host.** Live-host checks in a VM are verification, not use of the platform, and are expected before the MVP. Phase 2 also takes:
   - MCP logging: `logging/setLevel` from agents, and server `notifications/message` delivered to that session's agent and to the journal.
3. **Phase 3 (identity and permissions) shrinks to live permission changes that need no kbi-apply:**
   - periodic re-resolution of each connected agent's permissions every `policy_cache_ttl_secs` (ADR-0009 d12);
   - revocation in the router: closing sessions to servers the agent lost, sending `list_changed`, and disconnecting an agent whose account was removed.
4. **Phase 4 (kbi-apply) takes:**
   - the kernel control socket and kbi-apply's notifications, which trigger the same re-resolution at once;
   - `kbi agent refresh`;
   - installed packages joining the kernel's catalog;
   - **platform install**: the `kbi platform install` command, which runs as root, together with its requirement checks:
     - systemd version;
     - systemd-resolved and its stub (ADR-0024);
     - one filesystem for quarantine and packages (ADR-0010);
     - the userdb option offered only when nss-systemd and systemd-userdbd are active (ADR-0022).
5. **Phase 6 (agent-gateway) shrinks to:**
   - the agent-gateway server;
   - the kernel's profile request.

   MCP fixes instructions at `initialize`. The router therefore holds an agent's `initialize` response until the profile arrives, with a timeout after which it uses the fallback instructions (ADR-0019 d10).
6. **Phase 10 (notifications) is merged:**
   - server logging moves to Phase 2;
   - cancellation of relayed requests moves to Phase 11.
7. **Phase 11 (sampling and elicitation) also takes:**
   - cancellation of relayed requests (ADR-0007 d18);
   - per-session advertising of client capabilities from the agent's live connections (ADR-0014 d8). Sessions advertise no client capabilities until then.
8. **Phase 5 (per-agent core-fs) and Phase 9 (per-agent packages)** need no kernel routing work beyond:
   - for Phase 9, catalog entries marking per-agent instancing, so the routing target follows (ADR-0020).
9. **Each phase starts with a plan document** in `docs/plans/`, drawn from the decision register (`docs/adr/README.md`).

## Consequences

- Every remaining phase can be built and tested without waiting on a later one.
- Platform install has an owner, and the requirements it checks are tested in one place.
- Phases 3 and 6 are small, and Phase 10 is empty. The plan stays at fifteen numbered phases.
