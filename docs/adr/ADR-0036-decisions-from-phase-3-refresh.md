# ADR-0036: Decisions made while implementing Phase 3 section 1 (periodic re-resolution)

Date: 2026-11-17
Status: Proposed
Source: docs/plans/phase-3-plan.md, section 1 and its decisions log (commits `5c87c11`, `fa007e6`), and register section 26 item 28; recorded as an ADR at root's instruction that every decision gets one (docs/plans/README.md, item 5)

## Context

Section 1 made the router re-resolve each connected account's permissions periodically (ADR-0009 d12; ADR-0035 d1, d2).

## Decision

### From the plan

1. **The refresh cycle.** While any agent is connected, a timer runs every `policy_cache_ttl_secs` (default 300). When it fires, the router asks the driver to resolve each connected account once, by UID, whatever its number of connections. The driver resolves it off the router, as at connect, and every connection of the account gets the result.
2. **One path for every refresh.** Phase 4's control socket and `kbi agent refresh` use the same path, asking for one account at once.

### Made while building

3. **When the timer starts.** The timer starts when the first agent's permissions are resolved, not when the kernel starts. It is re-armed each time it fires while any resolved agent remains, and stops when none do. With one timer for all accounts, an account is refreshed between 0 and `policy_cache_ttl_secs` after a change, plus the lookup time.
4. **Connections on their first lookup are left alone.** A connection still waiting for its first lookup is neither refreshed nor updated by an account refresh; its own lookup sets its permissions.
5. **One lookup per account at a time.** An account whose refresh lookup is still running is not asked again on the next tick.
6. **Results apply to the whole account.** A refresh result replaces the whole permission set (username, servers, exec, full access) on every resolved connection of the account, including connections that arrived after the lookup was requested.
7. **Names.**
   - the `RefreshPermissions { uid }` output, the `PermissionsRefreshed { uid, result }` input and the `PermissionRefresh` timer;
   - the interval is `RouterSettings::permission_refresh`, from `[permissions] policy_cache_ttl_secs`.
8. **The driver** reuses the connect-time lookup, `permissions::resolve`, on a blocking thread. A lookup task that panics is reported as a failed lookup.
9. **A lookup timeout.** Without one, a lookup that never returns, for example on a hung NSS backend, would leave its account unrefreshed for good (decision 5) and a connection waiting at connect. Root agreed to a 10-second timeout for every lookup, built in section 3 (ADR-0038).

## Consequences

- A permission change made with ordinary tools reaches a connected agent within one interval, plus the lookup time.
- One slow account cannot stack up lookups.
