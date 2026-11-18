# Phase 2 Plan: First End-to-End Path

Date: 2026-11-09
Status: Complete. The live checks passed on Debian 13 (scripts/live/README.md)
References: architecture.md section 15 (Phase 2) and sections 12.2 to 12.5; ADR-0007 d5 to d7, ADR-0015 d2 to d5, ADR-0017 d7 to d11, ADR-0025

## Goal

The kernel runs a real server under real systemd units, with the lifecycle the design depends on, verified on a live host in a disposable VM:
- socket activation and lazy connect;
- idle release, the session cap and reconnect backoff;
- the listing cache, so listings are served without starting servers;
- failure reporting that names the cause, and `kbi server reset`;
- MCP logging.

Milestone: a client runs `kbi connect`, reaches the kernel, and calls `tools/call` on the server, on a live host.

Already done in Phase 1: `Type=notify`, no required system servers, the audit stream to the journal, and lazy connect.

## Sections

### 1. Session lifecycle in the router (ADR-0007 d5 to d7)

- **Idle release.** A ready session with no requests in flight and no subscriptions starts an idle timer (`idle_timeout_secs`, 300). The session is closed when the timer fires, unless it was used meanwhile. A native server exits when its last connection closes, and systemd reactivates it on the next connection.
- **Session cap** per shared server (`max_sessions_per_server`, 4; 2 at Ring 2). When an agent needs a new session and the cap is reached:
  - the kernel closes the least recently used idle session of that server, if there is one;
  - otherwise the request waits for a slot, up to the connect timeout, then fails with an error naming the cap.

  Per-agent servers are one instance per account, so the cap does not apply to them. Control sessions do not count towards it.
- **Reconnect backoff** per (account, server) target. After a session fails to connect or initialize, the target cools down for `reconnect_backoff_initial_ms`, doubling on each consecutive failure up to `reconnect_backoff_max_ms`. A success resets it.

### 2. Listing cache (ADR-0015 d2 to d5)

- **Writing.** After every complete live listing, the kernel writes the server's listings to `paths.listing_cache/<server>.json`, with the raw entries of all four kinds and the server's own instructions. The write is atomic: a temporary file, then a rename. The driver performs it; the router emits it as an output.
- **Loading.** At startup the driver reads the cache files and feeds them to the router. Listings come from the cache until a live listing replaces them. The cache serves:
  - Tier 1 tool listings, without starting the server;
  - `list_namespace_tools`, including the server's instructions;
  - prompts and resources.
- **Refresh on connect.** When a session to a server whose listings came from the cache becomes ready, the kernel fetches those listings live, updates the cache, and fans out any change.
- A corrupt or unreadable cache file is logged and ignored; the server is then listed live when needed.

### 3. MCP logging

- The kernel advertises `logging` to agents.
- `logging/setLevel` from an agent connection sets that connection's level. A session is shared by all of an account's connections, so the kernel sends each of that account's sessions the most verbose level any of its connections asked for. It sends `setLevel` only to servers that advertise `logging`.
- A server's `notifications/message`:
  - is always written to the journal, with the server and session;
  - goes only to the session's account (ADR-0007 d17), to each connection whose own level admits it.

### 4. Failure reporting and `kbi server reset` (ADR-0017 d10, d11)

- **Asking systemd why.** When a session fails to connect, the driver reads the server's socket and service state over D-Bus, read-only and unprivileged. It reports the cause in the failure, for example: `server core-fs failed: start limit reached; run "kbi server reset core-fs --agent alice"`.
- **Unit names** come from `kbi-names`:
  - `kbi-<name>` for system servers;
  - `kbi-mcp-<name>` for installed servers;
  - `kbi-core-fs@<user>` for per-agent core-fs.
- **The parked D-Bus code** is rewritten to read-only queries only. Its methods that start, stop, enable and reload units go: the kernel never controls units (ADR-0012 d13).
- **`kbi server reset <server> [--agent <user>]`** runs as root and calls `systemctl reset-failed` on the server's socket and service. It is the first administration command in the CLI.

### 5. A native server: minimal core-fs

The first server is core-fs, built on `kbi-server`, run by the real `kbi-core-fs@.socket` and `kbi-core-fs@.service` templates:
- read tools only: `read_file` and `list_directory`;
- its `skill://core-fs/SKILL.md` resource.

Phase 5 extends it with `write_file`, `execute_command`, `search_files` and `grep`, the sandbox drop-ins, path grants and network modes.

### 6. Live-host verification

`scripts/live/phase2.sh` runs as root in a disposable VM, like the systemd spike, and reports PASS or FAIL per check. Platform install arrives in Phase 4, so the script sets up what it needs directly, as test setup:
- binaries, units, `sysusers.d` and `tmpfiles.d`;
- a kernel.toml with short timeouts;
- one test agent account in `kbi-agents`.

Checks:
1. The kernel reaches `READY=1` with no system server running.
2. As the test agent, `kbi connect` completes `initialize` and `tools/list`, and `tools/call` returns file contents. Before the call, core-fs is socket-activated, and before it, not running.
3. Audit records appear in the journal in decision order.
4. After the connection closes and the idle timeout passes, the core-fs instance has stopped. A new call starts it again.
5. With a cache in place and core-fs stopped, `tools/list` is answered without starting it.
6. A server forced into its start limit is reported with the cause and the reset hint, and `kbi server reset` clears it.
7. A server's log message reaches the journal and the client.
8. Malformed input is answered without closing the connection.

## Design calls

These, and the decisions in each section above, are recorded in ADR-0034, with Phase 2's implementation details.

1. **The first server is core-fs, not a separate test server.** It is shipped, so it is in the kernel's catalog without the installed-package catalog from Phase 4. It runs under the real per-agent template, and the work carries into Phase 5. A separate test server would need a way into the catalog before Phase 4.
2. **Control sessions move to Phase 7.** Listings are fetched over agents' own sessions, and a refresh arrives on the session that announced it. The first need for a session with no agent behind it is the install-time cache fill (ADR-0015 d3).
3. **Backoff fails fast.** During a cool-down, a request needing that target fails at once with the last failure's reason and the time until the next attempt, instead of waiting.
4. **The cache refreshes on connect** (section 2): a cached listing is trusted until the server is next reached.
5. **Logging across shared sessions** (section 3): the most verbose level requested by the account's connections goes to each session, and filtering is per connection.

## Commit sequence

1. Session lifecycle: idle release, the session cap and backoff, with router tests.
2. Listing cache: the router's outputs and inputs, the driver's atomic file I/O, refresh on connect.
3. MCP logging.
4. Failure reporting over D-Bus, and `kbi server reset`.
5. Minimal core-fs on `kbi-server`.
6. The live-host script and its README. You run it in a disposable VM, and the results are recorded.

CI stays green at every commit. Commits 1 to 5 are tested in the test suite. Commit 6 adds the live checks.
