# ADR-0039: Decisions made while implementing Phase 3 section 4 (live-host checks), and the fix found by its first run

Date: 2026-11-17
Status: Proposed
Source: docs/plans/phase-3-plan.md, section 4, its decisions log and "Found by the first live run" (commits `ab96105` and `18cdf17`), and register section 26 item 33; recorded as an ADR at root's instruction that every decision gets one (docs/plans/README.md, item 5)

## Context

Section 4 added the live-host checks for permission changes (ADR-0035 d7). Their first run found a Phase 1 defect in `kbi connect`.

## Decision

### From the plan

1. **The live script** `scripts/live/phase3.py` runs after Phase 2's setup, with `policy_cache_ttl_secs = 3`, and checks:
   - a group grant reaching a connected client as `list_changed`, with the namespace in `list_namespace_tools`;
   - the revoke;
   - granting and revoking `kbi-exec`;
   - removing a second connected test agent, which closes its `kbi connect`.

### Made while building

2. **Shared helpers.** `scripts/live/common.py` holds setup, the MCP client, journal reading and the PASS/FAIL runner. Each phase script installs what it needs itself, so the scripts run in any order and can be re-run in the same VM. `phase2.py` was rewritten onto it, with the same eleven checks.
3. **The live client reads the bridge's output unbuffered,** with its own line buffer. The Phase 2 client read through Python's buffered pipe while waiting on the raw descriptor, so messages arriving together could sit unseen; Phase 3's three `list_changed` notifications arrive together.
4. **Test setup.**
   - `groupadd -f kbi-server-registry` stands in for the group kbi-apply creates at install;
   - the registry namespace comes from the catalog, so the registry server need not run;
   - on a re-run, the main agent is first removed from the server group and from `kbi-exec`.
5. **Timing.** Each check waits up to the TTL plus 10 seconds.
6. **Removal** uses `userdel -f` on a second agent, `kbi-live-agent2`, so the main agent survives re-runs. Its home is not removed, and the next run recreates the account.
7. **Exec** is checked by `list_changed` only, until core-fs's gated tools arrive in Phase 5.
8. **The audit check** wants at least four `permissions-changed` records (server grant and revoke, exec grant and revoke) and exactly one `agent-removed` since the run started.
9. **A stated caveat:** the checks assume NSS reads `/etc/passwd` and `/etc/group` directly. A caching service such as nscd or sssd could delay changes past the waits.

### Found by the first live run

10. **`kbi connect` exits when either side closes, even with its stdin still open** (ADR-0014 d1). The first run found that it lingered after the kernel closed its connection, because Tokio's stdin reader holds a blocking thread that a normal runtime drop waits for. The Phase 1 test had used in-memory streams, never the real stdin. `kbi_cli::run` now runs the CLI on a current-thread runtime shut down in the background, so process exit ends the blocked thread. The regression test, `cli/tests/exit_with_stdin_open.rs`, fails without the fix and passes with it.

## Consequences

- Live scripts are independent and repeatable in one VM.
- A client that keeps stdin open, as real clients do, sees `kbi connect` exit when the kernel closes the connection.
