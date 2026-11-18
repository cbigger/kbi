# ADR-0038: Decisions made while implementing Phase 3 section 3 (removed accounts, failed lookups and the lookup timeout)

Date: 2026-11-17
Status: Proposed
Source: docs/plans/phase-3-plan.md, section 3 and its decisions log (commits `db024f6`, `5f308ca`, `850d55c`), and register section 26 items 29 and 32; recorded as an ADR at root's instruction that every decision gets one (docs/plans/README.md, item 5)

## Context

Section 3 handled accounts that disappear, lookups that fail, and lookups that never return (ADR-0009 d12; ADR-0035 d3, d6).

## Decision

### From the plan

1. **Removed accounts.** An account that had a passwd entry and no longer has one has been removed. All its connections are closed, with an audit record.
2. **A failed lookup during a refresh** keeps the account's current permissions, is audited, and is retried on the next cycle. At connect, a failed lookup still refuses the connection.
3. **Lookup timeout** (root, from section 1): every lookup, at connect and on refresh, has a 10-second timeout in the driver. When it expires, the lookup is reported as failed: at connect, the connection is refused; on refresh, the current permissions are kept and the lookup is retried.

### Made while building

4. **When an account counts as removed.** The account had a username at its last lookup, and the refresh finds no passwd entry. An account that never had one stays connected, with what it had (ADR-0033 d10).
5. **Removing an account.**
   - One `agent-removed` audit record names the UID, the old username and the number of connections.
   - Every connection of the UID is closed, including one still on its first lookup, through the normal close path. That path cancels its calls at the servers and releases its subscriptions, and each connection gets its own `agent-closed` record.
   - Then the account's remaining sessions are ended. Nothing is answered, because no connection of the account is left to answer.
6. **A failed refresh lookup,** including a timeout, writes a `permissions-lookup-failed` audit record and changes nothing else.
7. **The timeout.**
   - The driver's `LOOKUP_TIMEOUT` is 10 seconds, a compiled-in constant rather than a kernel.toml key, like the listing caps (register section 26, item 8).
   - The message is "account lookup timed out after 10s".
   - A timed-out lookup keeps its blocking thread until NSS returns, and its result is discarded. Under a hung backend, each refresh cycle can add one such thread per account. Tokio's blocking pool is bounded, so the worst case is lookups queueing, not unbounded growth.

## Consequences

- A removed account loses every connection within one refresh interval, with every in-flight call cancelled at its server.
- A hung NSS backend cannot leave a connection waiting forever, or an account unrefreshed for good.
