# Phase 3 Plan: Identity and Permissions

Date: 2026-11-10
Status: Draft for review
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

Choices not specified above, recorded as each section is done. Those that shape later phases also go into register section 26 at the end of the phase.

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
