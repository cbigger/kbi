# ADR-0034: Decisions made in Phase 2 (first end-to-end path)

Date: 2026-11-17
Status: Proposed
Source: docs/plans/phase-2-plan.md (sections and design calls, approved by root), and register section 26 items 23 to 26; recorded as an ADR at root's instruction that every decision gets one (docs/plans/README.md, item 5)

## Context

Phase 2 added session lifecycle, the listing cache, MCP logging, failure reporting, a first native server and the first live-host checks. Its plan fixed the behaviour of each section and five design calls; Phase 2 kept no per-section decisions log. The details filled in while building went into register section 26 at the Phase 2 review (commit `a09249e`), together with Phase 1's. Items 23 to 26 cover the topics Phase 2 built, and are recorded here; this attribution is by topic, since the register does not name the phase.

Two Phase 2 decisions that changed earlier ADRs are already in ADR-0026 and are not repeated: `kbi server reset` also starts the socket (ADR-0026 d1), and listings are fetched over the needing agent's own session (ADR-0026 d2).

## Decision

### Section 1: session lifecycle (ADR-0007 d5 to d7)

1. **Idle release.**
   - A ready session with no requests in flight and no subscriptions starts an idle timer: `idle_timeout_secs`, default 300.
   - The session is closed when the timer fires, unless it was used meanwhile.
   - A native server exits when its last connection closes, and systemd reactivates it on the next connection.
2. **Session cap per shared server:** `max_sessions_per_server`, default 4, and `max_sessions_per_server_ring2`, default 2.
   - When an agent needs a new session and the cap is reached, the least recently used idle session of that server is closed, if there is one.
   - Otherwise the request waits for a slot, up to the connect timeout, then fails with an error naming the cap.
   - Per-agent servers are not capped, and control sessions do not count.
   - A shared server's cap comes from its catalog entry: the approval's `max_sessions`, or its ring's default. (Item 23.)
3. **Reconnect backoff per (account, server).**
   - After a session fails to connect or initialize, the target cools down for `reconnect_backoff_initial_ms` (default 1,000), doubling on each consecutive failure up to `reconnect_backoff_max_ms` (default 30,000). A success resets it.
   - **Backoff fails fast** (design call 3): while cooling, a request fails at once with the last failure's reason and the time until the next attempt.
   - A ready session that ends, and a wait for a slot that times out, do not cool down. (Item 23.)
4. **A cancelled request does not keep a session from idling,** because the server owes it no reply. (Item 23.)

### Section 2: the listing cache (ADR-0015 d2 to d5)

5. **Writing.** After every complete live listing, the kernel writes the server's listings to `paths.listing_cache/<server>.json`: the raw entries of all four kinds and the server's own instructions.
   - The write is atomic: a temporary file, then a rename. The router emits it as an output, and the driver performs it.
   - The file is one JSON document per server, format version 1, written in order. (Item 24.)
6. **Loading.** At startup the driver reads the cache files and feeds them to the router. Until a live listing replaces them, cached listings serve Tier 1 tool listings without starting the server, `list_namespace_tools` with the server's instructions, and prompts and resources.
7. **Refresh on connect** (design call 4). A cached listing is trusted until the server is next reached. When a session to it becomes ready, the kernel fetches the listings live, updates the cache and fans out any change.
8. **Failures and removal.**
   - A corrupt or unreadable cache file is logged and ignored, and the server is listed live when needed.
   - An uninstalled server's cache is deleted.
   - Mapping issues are audited when listings are fetched live, not when the cache is loaded. (Item 24.)

### Section 3: MCP logging

9. **Levels across shared sessions** (design call 5).
   - The kernel advertises `logging` to agents. `logging/setLevel` from a connection sets that connection's level.
   - Each session is sent the most verbose level any of its account's connections asked for, and only if its server advertises `logging`.
   - A connection that never set a level receives no server log messages. (Item 25.)
10. **A server's `notifications/message`** is always journaled under target `kbi::server`, with the server and session. It goes only to the session's account (ADR-0007 d17), to each connection whose own level admits it. (Item 25.)

### Section 4: failure reporting (ADR-0017 d10, d11)

11. **Asking systemd why.**
    - When a session fails to connect, the driver reads the server's socket and service state over D-Bus, read-only and unprivileged, using systemd's `LoadUnit`. It gives up after 2 seconds.
    - The cause is reported in the failure, with the reset hint, for example `run "kbi server reset core-fs --agent alice"`.
    - A server that dies before finishing `initialize` is reported as a closed session; its socket's failure is diagnosed on the next attempt. (Item 26.)
12. **Unit names** come from `kbi-names`: `kbi-<name>` for system servers, `kbi-mcp-<name>` for installed servers, and `kbi-core-fs@<user>` for per-agent core-fs.
13. **The parked D-Bus code** is reduced to read-only queries. Its methods that start, stop, enable and reload units are removed: the kernel never controls units (ADR-0012 d13).
14. **`kbi server reset <server> [--agent <user>]`** runs as root. It is the CLI's first administration command (ADR-0026 d1).

### Section 5: the first native server

15. **The first server is core-fs** (design call 1), not a separate test server. It is shipped, so it is in the kernel's catalog without the installed-package catalog of Phase 4, and it runs under the real per-agent template. It is built on `kbi-server`, with the read tools `read_file` and `list_directory` and its `skill://core-fs/SKILL.md` resource. Phase 5 adds the rest.

### Section 6: live-host verification

16. **Live checks run as root in a disposable VM** and report PASS or FAIL per check (`scripts/live/`). Until platform install exists (Phase 4), the script sets up what it needs directly, as test setup: binaries, units, `sysusers.d` and `tmpfiles.d`, a kernel.toml with short timeouts, and one test agent in `kbi-agents`. The plan listed eight checks; the script, `scripts/live/phase2.py`, runs eleven, and their results are recorded in `scripts/live/README.md` (11 passed on Debian 13, as reported there).

### Across the phase

17. **Control sessions move to Phase 7** (design call 2). Listings are fetched over agents' own sessions (ADR-0026 d2). The first need for a session with no agent behind it is the install-time cache fill (ADR-0015 d3).

## Consequences

- Idle servers stop on their own and restart on demand. A failing server costs little while it cools down, and the agent learns why it failed and how to reset it.
- Agents see Tier 1 tools and namespaces of servers that are not running.
- Server logs reach only the account whose session produced them.

## Alternatives considered

The plan gave reasons for its design calls but recorded no rejected alternatives beyond them, apart from design call 1: a separate test server would have needed a way into the catalog before Phase 4.
