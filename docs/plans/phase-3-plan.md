# Phase 3 Plan: Identity and Permissions

Date: 2026-11-10
Status: Complete. The live checks passed on Debian 13 (scripts/live/README.md)
References: architecture.md sections 9.5, 9.6 and 15 (Phase 3); ADR-0009 d9, d10, d12; ADR-0014 d6; ADR-0018 d16; ADR-0025 d3

## Goal

Permissions change while agents are connected, and the kernel follows. Group grants and revocations that root makes with ordinary Linux tools take effect within `policy_cache_ttl_secs`, without reconnecting:
- a lost server's sessions close;
- revoked exec stops gated calls;
- a removed account is disconnected;
- agents are told when what they can see changes.

Peer credentials, the NSS lookup, root agents, same-UID access and several connections per agent were built in Phase 1. The control socket and `kbi agent refresh`, which trigger the same re-resolution at once, are in Phase 4 (ADR-0025 d4).

## Sections

### 1. Periodic re-resolution, per account

- While any agent is connected, a refresh timer runs every `policy_cache_ttl_secs` (default 300).
- When it fires, the router asks the driver to resolve each connected account once, by UID, whatever its number of connections (ADR-0014 d6).
- The driver resolves it off the router, as at connect, and returns the result for the account. Every connection of the account gets it.
- The same path serves Phase 4's control socket and `kbi agent refresh`, which ask for one account at once.

### 2. Applying a change

The router compares the account's new permissions with the old ones:
- **Lost servers.** The account's sessions to them are closed. Requests in flight fail with -32003 "access to server X was revoked", rather than "unavailable". Subscriptions on those sessions end with them.
- **Revoked exec.** In-flight `write_file` and `execute_command` calls are cancelled: core-fs is sent `notifications/cancelled`, and the agent gets the same -32003 error. From Phase 5, core-fs terminates the cancelled command's processes.
- **A changed username** (the same UID, renamed) closes the account's per-agent sessions. Their socket paths are named by user.
- **Gained servers or exec** need no action beyond telling agents.
- **Telling agents.** Any change sends `tools`, `prompts` and `resources` `list_changed` to the account's initialized connections. KBI instructions stay as sent at `initialize`; `list_namespace_tools` without arguments shows the current namespaces (ADR-0019 d7).
- **Audit.** A `permissions-changed` record names the account, the servers gained and lost, and the change in exec.

### 3. Removed accounts, failed lookups and lookup timeouts

- **Removed.** An account that had a passwd entry and no longer has one has been removed. All its connections are closed, with an audit record (ADR-0009 d12).
- **A failed lookup** during a refresh keeps the account's current permissions, is audited, and is retried on the next cycle. At connect, a failed lookup still refuses the connection (Phase 1).
- **Lookup timeout.** Every lookup, at connect and on refresh, has a timeout of 10 seconds in the driver. When it expires, the lookup is reported as failed:
  - at connect, the connection is refused (fail closed);
  - on refresh, the current permissions are kept and the lookup is retried on the next cycle.

  A hung NSS backend therefore cannot leave a connection waiting forever, or an account unrefreshed for good (section 1 decision 7).

### 4. Live-host checks

- The helpers shared with Phase 2 move into `scripts/live/common.py`.
- `scripts/live/phase3.py` runs after Phase 2's setup, with `policy_cache_ttl_secs = 3`:
  1. **Grant:** `gpasswd -a kbi-live-agent kbi-server-registry`. Within a few seconds, a connected client receives `list_changed`, and `list_namespace_tools` shows `registry`. The registry server itself is not needed: the namespace comes from the catalog.
  2. **Revoke:** `gpasswd -d` the same group, and the namespace disappears, with `list_changed`.
  3. **Exec:** granting and revoking `kbi-exec` sends `list_changed`. Core-fs's gated tools arrive in Phase 5, which extends this check.
  4. **Removal:** `userdel -f` on a second test agent while it is connected closes its `kbi connect` within a few seconds.

## Design calls

Recorded in ADR-0035.

1. **Refresh is per account, not per connection.** All of an account's connections are one agent and share one lookup.
2. **One refresh timer**, running while any agent is connected, rather than one per account.
3. **A failed lookup during a refresh keeps the current permissions** and retries on the next cycle. A transient NSS failure does not disconnect every agent, and any revocation applies as soon as the lookup works again. A connect still fails closed.
4. **Revoking exec cancels gated calls.** The kernel's part, cancellation, is built now. Terminating processes is core-fs's response to the cancellation, built with `execute_command` in Phase 5.
5. **Lost-server failures are permission errors** (-32003), so an agent can tell a revocation from an outage.
6. **Removal means the UID has no passwd entry any more.** An account that never had one was already limited at connect: no username and no groups (register section 26).
7. **The live checks cover re-resolution, `list_changed` and removal.** Closing a session to a lost server needs a server an agent can lose and that actually runs. Until installed servers exist (Phases 4 and 7), it is covered by router tests only.

## Commit sequence

1. Account refresh: the refresh output and input, the timer, and the driver's lookup.
2. Applying changes: the diff, closing lost sessions, cancelling gated calls, the username change, `list_changed`, audit.
3. Removed accounts, failed lookups and the lookup timeout.
4. `scripts/live/common.py` and `phase3.py`, with the README.

CI stays green at every commit. Commits 1 to 3 are router and driver tests; commit 4 adds the live checks.

## Decisions made during implementation

Choices not specified above, recorded as each section is done. Those that shape later phases also go into register section 26 at the end of the phase. Each section's decisions, with the plan's own for that section, are recorded in an ADR: section 1 in ADR-0036, section 2 in ADR-0037, section 3 in ADR-0038, and section 4 with the live-run fix in ADR-0039. Where this log and an ADR differ, the ADR is right.

### Section 1: periodic re-resolution

1. **When the timer starts.** The refresh timer starts when the first agent's permissions are resolved, not when the kernel starts. It is re-armed each time it fires while any resolved agent remains, and stops when none do. There is one timer for all accounts, so an account is refreshed between 0 and `policy_cache_ttl_secs` after a change, plus the lookup time.
2. **Connections on their first lookup are left alone.** A connection still waiting for its first lookup is neither refreshed nor updated by an account refresh; its own lookup sets its permissions.
3. **One lookup per account at a time.** An account whose refresh lookup is still running is not asked again on the next tick.
4. **Results apply to the whole account.** A refresh result replaces the whole permission set (username, servers, exec, full access) on every resolved connection of the account. That includes connections that arrived after the lookup was requested.
5. **Names.**
   - the `RefreshPermissions { uid }` output, the `PermissionsRefreshed { uid, result }` input and the `PermissionRefresh` timer;
   - the interval is `RouterSettings::permission_refresh`, from `[permissions] policy_cache_ttl_secs`.
6. **The driver** reuses the connect-time lookup, `permissions::resolve`, on a blocking thread. A lookup task that panics is reported as a failed lookup.
7. **Lookups have no timeout yet.** A lookup that never returns, for example on a hung NSS backend, would leave that account unrefreshed for good, because of decision 3, and a connection waiting at connect. Root agreed to a 10-second timeout in the driver for every lookup, now part of section 3.

### Section 2: applying a change

1. **What counts as a change.** A change is any difference in the account's permission set: servers, exec, username or full access. An identical set after a refresh produces no audit record and no notifications.
2. **The audit record**, `permissions-changed`, lists servers gained and lost by group grant. Exec and the username are shown as `from` and `to`. Full access is not diffed: it follows the UID (root, or the kernel's own), which a refresh cannot change.
3. **Lost servers.** Every session the account owns to a server it no longer may use is closed.
   - Requests in flight on those sessions fail with -32003, data "access to server X was revoked".
   - A listing fetch that was running on such a session fails. Another agent's later request fetches it again.
   - A request that was waiting on that fetch gets the fetch's failure: -32603, data "access revoked".
4. **Renamed account.** Per-agent sessions whose user is not the new username are closed. Their requests fail with -32603 "the account was renamed", which is not a permission error, because access was not revoked. The next call opens the instance under the new name.
5. **Revoked exec.**
   - Calls are marked exec-gated when they are routed, by the compiled-in gate.
   - On revocation, the account's gated calls are cancelled in the order they were issued. A queued call is removed unsent. A sent call is followed by `notifications/cancelled` with reason "exec was revoked", and its late reply is ignored.
   - The agent gets -32003, data "exec was revoked".
   - Calls that are not gated continue.
6. **`list_changed`.** Any change sends all three, `tools`, `prompts` and `resources`, to the account's initialized connections. Which kinds changed is not worked out, because servers, exec and username-keyed promotions can each affect any of them.
7. **Rechecking a waiting namespace request.** When a listing arrives, a `list_namespace_tools` that was waiting for it is checked against current permissions. If access was lost meanwhile, the result is "unknown namespace". Waiting aggregated listings already filter when answered.
8. **Refactors:**
   - `Permissions::permits` and `Permissions::has_exec`, used by the connections' own checks too;
   - `end_session(session, reason, error)`, which idle release now uses as well;
   - `fail_session_requests_with`;
   - a shared `order_key` for kernel request IDs.

### Section 3: removed accounts, failed lookups and the lookup timeout

1. **When an account counts as removed.** The account had a username at its last lookup and the refresh finds no passwd entry. An account that never had one stays connected, with what it had (register section 26, item 22).
2. **Removing an account:**
   - one `agent-removed` audit record, naming the UID, the old username and the number of connections;
   - every connection of the UID is closed, including one still on its first lookup, through the normal close path. That path cancels its calls at the servers and releases its subscriptions, and each connection gets its own `agent-closed` record;
   - then the account's remaining sessions are ended. Nothing is answered, because no connection of the account is left to answer.
3. **A failed refresh lookup**, including a timeout, writes a `permissions-lookup-failed` audit record and changes nothing else.
4. **The timeout.**
   - The driver's `LOOKUP_TIMEOUT` is 10 seconds, a compiled-in constant rather than a kernel.toml key, like the listing caps in register 26, item 8.
   - It applies to the lookup at connect and to every refresh. The message is "account lookup timed out after 10s".
   - A timed-out lookup keeps its blocking thread until NSS returns, and its result is discarded. Under a hung backend, each refresh cycle can add one such thread per account. Tokio's blocking pool is bounded, so the worst case is lookups queueing, not unbounded growth.

### Section 4: live-host checks

1. **Shared helpers.** `scripts/live/common.py` holds setup, the MCP client, journal reading and the PASS/FAIL runner. Each phase script installs what it needs itself, so the scripts run in any order and can be re-run in the same VM. `phase2.py` was rewritten onto it with the same eleven checks.
2. **Client bug fixed.** The client now reads the bridge's output unbuffered, with its own line buffer. The Phase 2 client read through Python's buffered pipe while waiting on the raw descriptor, so messages arriving together could sit unseen in the buffer. Phase 2's replies arrived one at a time, so it never bit; Phase 3's three `list_changed` notifications arrive together. The fixed logic was tested here against a stand-in process.
3. **Test setup.**
   - `groupadd -f kbi-server-registry` stands in for the group kbi-apply creates when a server is installed;
   - the registry namespace comes from the catalog, so the registry server need not run;
   - on a re-run, the main agent is first removed from the server group and from `kbi-exec`.
4. **Timing.** `policy_cache_ttl_secs = 3`, and each check waits up to the TTL plus 10 seconds.
5. **Removal** uses `userdel -f` on a second agent, `kbi-live-agent2`, so the main agent survives re-runs. Its home is not removed, and the next run recreates the account.
6. **Exec** is checked by `list_changed` only, until core-fs's gated tools arrive in Phase 5.
7. **The audit check** wants at least four `permissions-changed` records (server grant and revoke, exec grant and revoke) and exactly one `agent-removed` since the run started.
8. **Caveat, in the README:** the checks assume NSS reads `/etc/passwd` and `/etc/group` directly. A caching service such as nscd or sssd could delay changes past the waits.

### Found by the first live run

1. **`kbi connect` did not exit when the kernel closed its connection** while the client kept stdin open, which is what clients do. `tokio::io::stdin()` reads on a blocking thread, and the runtime, dropped normally at the end of `main`, waited for that read. The bridge was correct; the process lingered. This was a Phase 1 bug, missed because the Phase 1 test of "the bridge ends when the kernel closes" exercised the relay on in-memory streams, never the real stdin.
2. **The fix.** `kbi_cli::run` runs the CLI on a current-thread runtime and shuts it down in the background, so process exit ends the blocked thread. This is now what ADR-0014 d1 requires: the bridge exits when either side closes.
3. **The regression test**, `cli/tests/exit_with_stdin_open.rs`, makes stdin a pipe whose writer stays open and checks that `run` returns at once. It fails without the fix (checked) and passes with it.
