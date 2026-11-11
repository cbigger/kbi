# Live-host checks

Scripts that check a phase's milestone on a real host with systemd. They run as root in a **disposable VM**, change the system, and do not undo their changes. This is verification, not use of the platform (ADR-0025 d2).

Shared setup and helpers are in `common.py`. Each script installs what it needs itself, so the scripts run in any order, and re-running one in the same VM is fine.

## Phase 2: `phase2.py`

The kernel, `kbi connect` and core-fs under their real units: socket activation, idle release, the listing cache, failure reporting and `kbi server reset`.

### Running it

In the VM, from the repository root:

```sh
cargo build --release -p kbi-kernel -p kbi-cli -p kbi-core-fs
sudo KBI_LIVE_DISPOSABLE=1 python3 scripts/live/phase2.py
```

`--bin <dir>` points at binaries built elsewhere, for the same architecture and a compatible glibc. It needs `python3`, `runuser` (util-linux) and systemd 250 or later. systemd-resolved is not needed: nothing in Phase 2 uses the network.

### What it sets up

Platform install arrives in Phase 4, so the script does the following directly, as test setup:
- installs the binaries to `/usr/lib/kbi/` and `/usr/bin/kbi`;
- installs `sysusers.d` and `tmpfiles.d`, and applies them;
- installs `/etc/kbi/kernel.toml` with `idle_timeout_secs = 3`, and the shipped `tiers.yaml`;
- installs the kernel and core-fs units into `/etc/systemd/system/`;
- creates the agent `kbi-live-agent` in `kbi-agents`, with `~/hello.txt`;
- writes the home binding that kbi-apply will render from Phase 4 (`BindPaths=`, `WorkingDirectory=`, `HOME`) as a drop-in for `kbi-core-fs@kbi-live-agent.service`.

### Checks

| Check | What passes |
|---|---|
| `kernel-ready` | `kbi-kernel.service` is active (running) after `READY=1`, with no system server running. |
| `end-to-end` | As the agent, `kbi connect`: `initialize`, `tools/list` shows `core-fs__read_file`, and `tools/call` returns `~/hello.txt`. |
| `socket-activation` | core-fs is inactive before the client connects and active after. |
| `malformed-input` | Invalid JSON gets -32700, and the connection still answers `ping`. |
| `audit-order` | The journal has `agent-connected`, `session-opened` and `session-ready` audit records, in that order. |
| `idle-release` | After the client leaves and the idle timeout passes, core-fs has stopped. |
| `reactivation` | The next call starts core-fs again. |
| `listing-cache` | `core-fs.json` was written, and after a kernel restart `tools/list` is answered with core-fs still stopped. |
| `failure-reported` | With core-fs broken (`ExecStart=/bin/false`, start limit 2), the error names "start limit reached" and `kbi server reset core-fs --agent kbi-live-agent`. |
| `server-reset` | With the breakage removed, `kbi server reset` makes core-fs reachable again. |
| `non-agent-refused` | `kbi connect` as `nobody` exits with an error saying the account is not an agent. |

Server log messages (Phase 2 section 3) are not checked live: core-fs sends none. The router tests cover them, and a live check comes with the first server that logs.

On a failure, the script prints where to look: `journalctl -u kbi-kernel.service` and `journalctl -u kbi-core-fs@kbi-live-agent.service`.

### Runs so far

| Date | Host | systemd | Result |
|---|---|---|---|
| 2026-11-10 | Debian 13 (trixie), fresh disposable Qubes VM, clean release build | not captured | 11 passed, 0 failed (reported; the output was not kept) |
| 2026-11-10 | Debian 13 (trixie), disposable Qubes VM, after the move to `common.py` | not captured | 11 passed, 0 failed (reported) |
| 2026-11-10 | Debian 13 (trixie), disposable Qubes VM, with the `kbi connect` exit fix | not captured | 11 passed, 0 failed (reported) |

## Phase 3: `phase3.py`

Permission changes made with ordinary Linux tools while agents are connected.

### Running it

```sh
cargo build --release -p kbi-kernel -p kbi-cli -p kbi-core-fs
sudo KBI_LIVE_DISPOSABLE=1 python3 scripts/live/phase3.py
```

### What it sets up

The same setup as Phase 2, with the following additions:
- `policy_cache_ttl_secs = 3`, so changes are picked up within seconds;
- a second agent, `kbi-live-agent2`;
- the group `kbi-server-registry`, which kbi-apply will create when a server is installed (Phase 4).

The registry server itself does not run. Its namespace comes from the kernel's catalog of shipped servers.

The checks assume account lookups read `/etc/passwd` and `/etc/group` directly, as on a stock install. A caching service such as nscd or sssd can delay the changes past the checks' waits.

### Checks

| Check | What passes |
|---|---|
| `server-granted` | After `gpasswd -a kbi-live-agent kbi-server-registry`, the connected client receives `tools/list_changed`, and `list_namespace_tools` shows `registry`. |
| `server-revoked` | After `gpasswd -d`, the client receives `tools/list_changed`, and `registry` is gone. |
| `exec-granted-and-revoked` | Adding and removing `kbi-exec` each send `tools/list_changed`. Core-fs's gated tools arrive in Phase 5, which extends this check. |
| `removed-account-disconnected` | After `userdel -f kbi-live-agent2` while it is connected, the kernel ends its `kbi connect` within a few seconds. |
| `audit-records` | The journal has at least four `permissions-changed` records and one `agent-removed`. |

Closing a session to a server an agent lost is covered by the router tests until a losable server that runs exists (Phases 4 and 7).

### Runs so far

| Date | Host | systemd | Result |
|---|---|---|---|
| 2026-11-10 | Debian 13 (trixie), disposable Qubes VM | not captured | 4 passed, 1 failed: `removed-account-disconnected`. The kernel removed the account (the audit check passed), but `kbi connect` did not exit while its stdin stayed open. Fixed in the CLI. |
| 2026-11-10 | Debian 13 (trixie), disposable Qubes VM, with the `kbi connect` exit fix | not captured | 5 passed, 0 failed (reported) |
