# Kernel Bound Intelligence (KBI) Platform

## Architectural Plan

Revision 3, 2026-11-05. Incorporates ADR-0001 to ADR-0006 (docs/adr/kbi-adr-package-1.md) and ADR-0007 to ADR-0044 (docs/adr/). The decisions in force are listed by topic in docs/adr/kbi-decision-register.md. Section references in this document are to Revision 3 unless stated otherwise.

### Changes in this revision

- **Purpose and principles stated first.** The overview now opens with the platform's purpose and the design principles that govern every later section (1.1, 1.4).
- **One MCP session per agent and server.** Native servers accept many connections, and the shim runs one stdio child or HTTP session per connection. Server requests (sampling, elicitation, roots) are attributed to an agent and a call, or refused. Responses and notifications are accepted only for state their session owns (ADR-0007; sections 12 and 13).
- **kbi-apply renders units from typed requests.** It no longer validates unit text written by policy. Staging directories are gone (ADR-0008; 3.4, 10).
- **Account changes come only from root.** Agent-gateway is read-only. Agent records are written by the root CLI, and revocation is immediate (ADR-0009; 9).
- **One writer per file.** Packages are digest-bound and unpacked from a strict tar format. Install, update and uninstall flows are defined end to end (ADR-0010; 10).
- **Separate socket directories, and agents as ordinary Linux accounts.** Agents can be created or adopted, and follow `useradd` conventions (ADR-0011; 3, 9, 11).
- **Unit corrections.** Egress reachability, Ring 2 runtime compatibility, resolver access, the polkit grant removed, and CI verification (ADR-0012; 3).
- **Wire-name mapping instead of exclusion,** and verbatim-prefixed resource URIs with complete rewriting (ADR-0013; 13.3).
- **The `kbi connect` client bridge.** Several connections per agent are supported, and core-fs works for any account, including root (ADR-0014; 3.5, 9.4).
- **Listings come from servers,** cached by the kernel. Manifests no longer carry tool schemas (ADR-0015; 4, 12).
- **Agent network modes** (none, proxied, full). Authorization hosts are discovered, rotated tokens are stored, and plain-HTTP endpoints use direct mode (ADR-0016; 3.5, 3.6, 4).
- **A single router task** with per-connection I/O. System servers are lazy and optional. Failures are reported with their cause (ADR-0017; 12, 13).
- **Protocol conformance:** resources, prompts, pagination, null IDs, server protocol revision, profile-field enforcement and honest configuration (ADR-0018).
- **KBI instructions,** the per-agent `instructions` assembled by agent-gateway, are defined as the delivery path for tiered discovery (ADR-0019; 7).
- **Server identity.** Shared servers run as static service accounts (`kbi-mcp-<name>`), and system servers as static accounts. Packages may be per-agent: approved by root, running as each agent. Only the egress proxies still use DynamicUser (ADR-0020; 1.5, 3, 9.8).
- **Gaps closed.** The registry reads quarantine directly. The sampling server's network comes from a root-written sampling approval. Approved private destinations carry an address range (ADR-0021; 3.3, 3.6, 10).
- **Verification results.** systemd behaviour verified on systemd 257. Shadow-utils is the default account back end, with userdb as an install-time option. The minimum wire budget is 34 (ADR-0022; 3.4, 6, 9.3, Appendix A).
- **No per-tool permissions.** `tier1_gated` is removed from `tiers.yaml`. The compiled-in exec gate is the only tool-level gate (ADR-0023; 8).
- **systemd-resolved is required.** Egress proxies resolve names only through its stub at `127.0.0.53`. Platform install checks for it and refuses without it (ADR-0024; 3.7, 3.8, Appendix A).
- **YAML and the catalog.** kbi-apply parses no package-supplied YAML; it reads root-authored records. The kernel learns installed servers from a catalog kbi-apply generates from approval records (ADR-0027; 10.1, 10.3).
- **Decisions from Phases 1 and 2.** `kbi server reset` also starts the socket; listings are fetched over agents' own sessions; `dev.kbi/originalName` marks mapped names only; there is no non-systemd running mode (ADR-0026).
- **Path grants and Ring 0 capabilities.** Path grants are binds. A shared server with a grant under a home directory gets `ProtectHome=tmpfs`, and Ring 2 hides a directory holding a grant with an empty tmpfs rather than making it inaccessible, so a grant beneath a hidden directory is not silently unreachable. Capabilities are refused at Ring 2 only, so Ring 0 may have them (ADR-0028; 3.4, 3.9).
- **Decisions from packages (Phase 4a section 5).** Link targets climb only at their start, so no combination of links leaves a package; control characters refused in paths; a 2 GiB stream limit and a required end marker; `renameat2` without replacement and one `syncfs` per stage; descriptors refused on both sockets (ADR-0044; 10.4).
- **Packages: root's decisions before section 5.** POSIX ustar and pax only, with the pax keys common tools write; `git archive`'s comment header; `./` paths; the descriptor read with `recvmsg`; quarantine entries named by hex and staged privately; expiry swept on every stage; no output record for packages; `result` in audit records; Phase 4a's root-only checks with 4b's (ADR-0043; 3.4, 10.4).
- **Revision 3's own details as an ADR.** The sixteen details written when this revision was assembled, kept until now only in register section 26, are recorded as ADR-0042. None changes a decision.
- **Verification stays on Debian.** The planned run on a second distribution is dropped. The userdb back end is checked on a Debian host with `systemd-userdbd` installed (ADR-0041; Appendix A).
- **Earlier phases' decisions as ADRs.** Every decision of Phases 1 to 3, and the Phase 4 plan's design decisions 3 to 8, kept until now in plans and register section 26, is recorded as an ADR (ADR-0033 to ADR-0040).
- **Decisions from kbi-apply's protocol, outputs and checks (Phase 4a sections 1 to 3).** The framing, peer rules and audit log; records per request subject, foreign files saved aside, and reloads only on change; request bounds, reserved environment keys, equality with the approval's ring, transport and package, and strict approval records (ADR-0030, ADR-0031, ADR-0032; 3.4).
- **Decisions from rendering (Phase 4a section 4).** Every server has a config file; package directories are named by the digest's hex part; entries hold no quotes or backslashes; the Ring 0 template, syscall filters and fixed template values; how values are encoded; which `verify` output blocks an install; per-agent template rendering moves to Phase 4 (ADR-0029; 3.4, 3.7 to 3.11, 10, 15).
- **Phase plan after Phase 1.** Phase 1 built much of the later kernel work. Phase 3's control socket moves to Phase 4, platform install gets a home in Phase 4, Phase 10 is merged into Phases 2 and 11, and Phase 6 shrinks to the agent-gateway server (ADR-0025; 15).

---

## 1. Overview

### 1.1 Purpose

An agent that can reach many MCP servers quickly drowns in tools. If every tool name and schema from every server is listed in the client's context, the listing crowds out the actual work and makes tasks that span several servers harder, not easier.

KBI presents all of an agent's permitted servers to the agent's client as **one MCP server**, and keeps the client's context small:

- a short set of **directly listed tools** (Tier 1);
- a **map of everything else**: namespaces with one-line summaries, delivered in KBI's own MCP `instructions` (section 7);
- **detail on demand**, through two meta-tools: `list_namespace_tools` for a namespace's tools and schemas, and `read_skill` for its usage guide.

Every design choice that affects what a client sees is judged against this purpose (ADR-0019 d1).

### 1.2 What KBI is

KBI is a microkernel platform for hosting, securing and orchestrating MCP servers on a Linux desktop:

- The **kernel** is a stateful JSON-RPC 2.0 message router.
- **MCP servers** run as socket-activated systemd services with sandboxed service accounts.
- **Agents** are Linux accounts. They connect through the kernel's Unix socket, and the Linux security model (users, groups, namespaces, cgroups, seccomp) maps onto MCP access control.

The kernel implements the MCP 2025-11-25 revision: tools, resources, prompts, sampling, elicitation, roots, progress, logging, cancellation and the notification types. MCP tasks are deferred and not advertised until implemented (ADR-0018 d3).

### 1.3 Components

| Component | Kind | Role |
|---|---|---|
| Kernel (`kbi-kernel`) | Router | Aggregates, routes, rewrites names, enforces permissions and tiers, attributes server requests, relays sampling and elicitation, and audits every security decision. The only component that implements MCP aggregation and enforcement. |
| `kbi connect` | Part of the `kbi` CLI | Stdio bridge between an MCP client and `kernel.sock` (section 9.4). |
| kbi-apply | Root helper, not an MCP server | The only writer of derived host state: units, packages, profiles, generated configuration, account records and groups. Renders units from typed requests (sections 3.4 and 10). |
| kbi-shim | Helper, not an MCP server | Adapts stdio and Streamable HTTP servers to the socket contract, one child or HTTP session per kernel connection. |
| kbi-egress | Helper, not an MCP server | CONNECT-only forward proxy with hostname allow-lists. One instance per proxied server or agent. |
| policy | System MCP server | Turns a manifest, the ring defaults and the approved values into typed requests for kbi-apply. |
| registry | System MCP server | Validates manifests from quarantine. Serves the read-only catalog and skills. |
| sampling | System MCP server | Fallback LLM access for agents without sampling. Token ledger. |
| agent-gateway | System MCP server | Assembles each agent's profile: tier placement and KBI instructions (section 7). |
| core-fs | System MCP server, one instance per agent | Filesystem and command tools, running as the agent's own account. |
| `kbi` CLI | Root administration tool | Writes admin inputs (approval and agent records, config, credentials, tiers) and drives kbi-apply. |

Shared crates: `kbi-names` (server-name grammar, shipped names, username checks), `kbi-manifest` (one manifest definition), and the KBI server helper crate (sd_listen_fds, multiple sessions, correlation echo).

### 1.4 Design principles

1. **Purpose first.** Section 1.1 governs what clients see.
2. **Root is root.** The security model protects against non-root components: untrusted packages and servers, agents, and compromised unprivileged KBI components. It never protects against root. KBI does not refuse, taint or penalize the results of root's own changes (drop-ins, edited files, manual group changes). It reports them where useful.
3. **Follow Linux conventions.** Agents are ordinary accounts. Adding and removing them behaves like `useradd` and `userdel`. systemd customization works as it does for any unit. Users inherit the knowledge and warnings that come with Linux.
4. **The kernel is mechanism; servers are policy and presentation.** The kernel routes, enforces, attributes and delivers. Decisions about presentation and tier policy (agent-gateway) and about what a server needs (policy) live in servers.
5. **One writer per file, typed requests across privilege boundaries.** No caller-supplied text crosses into a root-written file.
6. **Refuse what cannot be attributed.** Every message has an owning session and, where it matters, an owning request.
7. **Fit the target.** A personal desktop: one agent account and its sub-agents, and a modest number of servers. Design for clarity and auditability over throughput.

### 1.5 Trust rings

Each server is assigned a ring, which selects its sandbox template. The ring floors are compiled into kbi-apply (section 3.4).

- **Ring 0:** shipped system servers. A package receives Ring 0 only when root grants it in the approval record; a manifest alone cannot claim it.
- **Ring 1:** trusted packages. Strict system protection, its own state directory, network in direct or proxied mode where approved, and moderate limits.
- **Ring 2:** untrusted packages. No network, no capabilities, a temporary filesystem over `/var`, strict syscall filtering and tight limits. Sampling and elicitation are denied unless root overrides. Attribution never relies on the server's own claims. Only the socket and stdio transports are allowed.

**Identity is separate from the ring** (ADR-0020 d1). A ring says how tightly a server is sandboxed; its identity says which account it runs as:
- a **shared** server (the default) runs as its own static service account, `kbi-mcp-<name>`, and serves every permitted agent, like a system service;
- a **per-agent** server, approved by root, runs as each agent's own account, one instance per agent, like an application.

---

## 2. Directory Structure

```
kbi/
├── README.md
├── LICENSE
├── Cargo.toml                          # workspace root (Rust)
├── Cargo.lock
│
├── docs/
│   ├── architecture.md                 # this document
│   ├── security-model.md               # rings, threat model (non-root threats), same-UID access
│   ├── packaging.md                    # package format: tar layout, manifest, SKILL.md
│   ├── agent-integration.md            # kbi connect, KBI instructions, meta-tools, for client authors
│   ├── protocol-extensions.md          # dev.kbi/* _meta keys: relatedRequestId, originalName, originalUri
│   └── notes/                          # notes for later versions; not decision records
│
├── spec/
│   ├── manifest-schema.json            # kbi-manifest.yaml
│   ├── sampling-profile-schema.json    # sampling and elicitation profiles
│   ├── tier-config-schema.json         # tiers.yaml (tier1 as {server, tools}, hide lists)
│   ├── apply-request-schema.json       # typed requests accepted by kbi-apply
│   ├── approval-record-schema.json     # /etc/kbi/approvals/<server>.yaml
│   ├── agent-record-schema.json        # /etc/kbi/agents/<user>.toml
│   └── file-ownership.json             # the ownership table (10.3), used by kbi doctor and CI
│
├── crates/                             # shared libraries
│   ├── kbi-names/                      # server-name grammar, shipped names, username check,
│   │                                   #   wire names, kbi:// URIs, socket paths, unit names
│   ├── kbi-manifest/                   # single manifest definition (policy, registry, CLI)
│   ├── kbi-tiers/                      # single tiers.yaml definition (kernel, agent-gateway, CLI)
│   ├── kbi-apply-protocol/             # kbi-apply's framing, request types and client (apply, CLI)
│   └── kbi-server/                     # server helper: sd_listen_fds, many sessions,
│                                       #   automatic dev.kbi/relatedRequestId echo
│
│   ╔══════════════════════════════════════════════╗
│   ║  KERNEL: the MCP message router              ║
│   ╚══════════════════════════════════════════════╝
│
├── kernel/                             # a library (router, driver) and the kbi-kernel binary
│   ├── Cargo.toml
│   ├── tests/driver.rs                 # the driver over real sockets on temporary paths
│   └── src/
│       ├── main.rs                     # config, sockets from sd_listen_fds, READY=1, run the driver
│       ├── lib.rs
│       ├── config.rs                   # /etc/kbi/kernel.toml; unknown keys warn
│       │
│       ├── driver/                     # all I/O around the router (ADR-0017 d1 to d5)
│       │   ├── mod.rs                  # router task, inbox, connections, timers, audit queue,
│       │   │                           #   unit diagnosis on connect failures
│       │   ├── framing.rs              # newline framing, max_message_bytes, writer queues
│       │   ├── cache.rs                # listing cache files: load at startup, ordered atomic writes
│       │   └── startup.rs              # shipped catalog, tiers.yaml with fallback
│       │
│       ├── router/                     # the I/O-free state machine: owns all state
│       │   ├── mod.rs                  # Router::handle(Input) -> Vec<Output>
│       │   ├── types.rs                # inputs, outputs, identifiers, catalog, audit events
│       │   ├── agent.rs                # agent connections and the agent-side handshake
│       │   ├── session.rs              # server sessions and the server-side handshake
│       │   ├── lifecycle.rs            # idle release, session cap, reconnect backoff
│       │   ├── refresh.rs              # periodic re-resolution, revocation, removed accounts
│       │   ├── requests.rs             # routing, ID rewriting, cancellation, progress
│       │   ├── listings.rs             # paged fetches, refresh, list_changed fan-out
│       │   ├── table.rs                # wire-name mapping and the routing table
│       │   ├── cache.rs                # listing cache documents
│       │   ├── discovery.rs            # aggregated listings and the meta-tools
│       │   ├── instructions.rs         # fallback KBI instructions, untrusted text
│       │   ├── resources.rs            # resources, prompts, completion, subscriptions
│       │   ├── rewrite.rs              # kbi:// URIs in results
│       │   ├── logging.rs              # MCP logging
│       │   ├── errors.rs
│       │   └── tests.rs                # deterministic router tests (ADR-0017 d6)
│       │
│       ├── jsonrpc/                    # parser, types (optional response id), serializer
│       ├── mcp/protocol.rs             # method and notification names
│       ├── permissions/                # SO_PEERCRED, NSS lookup off the router, grants
│       ├── systemd/                    # READY=1 and watchdog, journald, read-only unit state
│       ├── sampling/                   # profile, content checks, budgets: parked for Phase 11
│       ├── elicitation/                # placeholder (Phase 11)
│       └── tasks/                      # deferred; not advertised (ADR-0018 d3)
│
│   ╔══════════════════════════════════════════╗
│   ║  SYSTEM SERVERS                          ║
│   ╚══════════════════════════════════════════╝
│
├── servers/
│   ├── policy/
│   │   └── src/
│   │       ├── main.rs                 # kbi-server helper; socket transport
│   │       ├── tools.rs                # build_requests (root CLI only), show_policy (read-only)
│   │       ├── requests.rs             # manifest + ring defaults + approved values -> typed requests
│   │       ├── ring_defaults.rs        # non-floor defaults per ring
│   │       └── skill.md
│   │
│   ├── registry/
│   │   └── src/
│   │       ├── main.rs
│   │       ├── tools.rs                # validate_package, search, get_manifest, list_installed,
│   │       │                           #   forget (root CLI only, on uninstall)
│   │       ├── resources.rs            # catalog, installed list
│   │       ├── package.rs              # manifest validation (kbi-manifest), SKILL.md presence
│   │       ├── skill_stub.rs           # SKILL.md stub if missing
│   │       └── skill.md
│   │
│   ├── sampling/
│   │   └── src/
│   │       ├── main.rs
│   │       ├── tools.rs                # configure_model, set_budget, get_usage, list_models
│   │       ├── provider.rs             # LLM provider abstraction
│   │       ├── fallback.rs             # completions for agents without sampling
│   │       ├── budget_db.rs            # per-agent, per-server token ledger
│   │       └── skill.md
│   │
│   ├── agent-gateway/
│   │   └── src/
│   │       ├── main.rs
│   │       ├── profile.rs              # assemble profile for an agent (tier placement + instructions)
│   │       ├── tier_config.rs          # tiers.yaml: placement, promotions, hide lists
│   │       ├── instructions.rs         # KBI instructions template (formerly system_prompt.rs)
│   │       └── skill.md
│   │
│   └── core-fs/                        # one instance per agent, runs as the agent's account
│       ├── tests/session.rs
│       └── src/
│           ├── main.rs                 # listening socket from systemd; exits when idle
│           ├── lib.rs                  # read_file, list_directory, SKILL.md (Phase 2);
│           │                           #   search_files, grep, write_file, execute_command,
│           │                           #   command lifecycle, proxied relay (Phase 5)
│           └── skill.md
│
│   ╔══════════════════════════════════════════════════════════╗
│   ║  HELPERS: small non-MCP programs with a single purpose   ║
│   ╚══════════════════════════════════════════════════════════╝
│
├── apply/                              # kbi-apply, runs as root
│   ├── tests/protocol.rs               # the request loop over real sockets on temporary paths
│   ├── tests/package.rs                # archives from real tools, hostile archives, install
│   ├── tests/render.rs                 # golden units (tests/golden/), round trip, hostile values
│   └── src/
│       ├── main.rs                     # fds "units" and "admin" from systemd
│       ├── server.rs                   # request loop: check, render, verify, write; rerender
│       ├── peer.rs                     # SO_PEERCRED and SO_PEERGROUPS; peer rules per socket
│       ├── requests.rs                 # typed requests: grammars, bounds, closed sets
│       ├── checks.rs                   # ring floors; approval records; host state
│       ├── approval.rs                 # approval records (root-authored YAML)
│       ├── layout.rs                   # the fixed host paths (parameters for tests only)
│       ├── render/                     # compiled-in templates (unit.rs), per-directive
│       │                               #   encoders (encode.rs), profiles (profile.rs)
│       ├── verify.rs                   # systemd-analyze verify before install
│       ├── outputs.rs                  # hashes, atomic writes, saved edits, daemon-reload
│       ├── audit.rs                    # append-only audit log
│       ├── package/                    # staging, expiry, install, removal (mod.rs); the
│       │                               #   strict tar reader (tar.rs); dirfd operations (fsops.rs)
│       ├── accounts/                   # shadow-utils and userdb back ends; agent records
│       │                               #   and server accounts
│       └── notify.rs                   # kernel control socket
│
├── shim/                               # kbi-shim, inside the server's sandbox
│   └── src/
│       ├── main.rs
│       ├── listen_fds.rs               # accept many kernel connections
│       ├── stdio_bridge.rs             # one stdio child per connection
│       ├── http_client.rs              # one Streamable HTTP session per connection;
│       │                               #   POST-stream attribution; MCP-Protocol-Version header
│       ├── loopback_relay.rs           # loopback TCP to the egress socket, proxy env vars
│       └── credentials.rs              # seed credential, rotated tokens in StateDirectory
│
├── egress/                             # kbi-egress (CONNECT only)
│   └── src/
│       ├── main.rs                     # --server <name> or --agent <user>
│       ├── allowlist.rs
│       ├── connect.rs
│       ├── dns.rs                      # resolution, address table, IPv4-mapped normalization
│       └── audit.rs
│
│   ╔═══════════════════════════════════════════╗
│   ║  SYSTEMD UNITS (shipped)                  ║
│   ╚═══════════════════════════════════════════╝
│
├── units/
│   ├── kbi.target
│   ├── kbi-kernel.service
│   ├── kbi-kernel.socket               # agent listener
│   ├── kbi-kernel-control.socket       # kbi-apply notifications
│   ├── kbi-apply.service
│   ├── kbi-apply-units.socket          # requests from policy
│   ├── kbi-apply-admin.socket          # requests from the root CLI
│   ├── kbi-apply-boot.service          # applies agent records at boot
│   ├── system/                         # system servers (static, Ring 0)
│   │   ├── kbi-policy.{service,socket}
│   │   ├── kbi-registry.{service,socket}
│   │   ├── kbi-sampling.{service,socket}
│   │   └── kbi-agent-gw.{service,socket}
│   └── instances/
│       ├── kbi-core-fs@.{service,socket}         # one per agent
│       ├── kbi-egress@.{service,socket}          # one per proxied server
│       └── kbi-agent-egress@.{service,socket}    # one per proxied agent
│   # Installed-server unit templates are compiled into kbi-apply (apply/src/render/).
│
├── config/
│   ├── kernel.toml
│   ├── apply.toml
│   ├── tiers.yaml
│   ├── tmpfiles.d/kbi.conf             # /run/kbi directories (3.10)
│   ├── sysusers.d/kbi.conf             # platform accounts (3.10)
│   └── ring-defaults/ring{0,1,2}.yaml  # non-floor defaults read by policy
│
├── cli/                                # the kbi command; each phase adds its commands
│   ├── tests/end_to_end.rs             # client, bridge, kernel and servers in process
│   ├── tests/exit_with_stdin_open.rs   # the bridge exits with its client's stdin still open
│   └── src/
│       ├── lib.rs                      # run(): the runtime, shut down without waiting on stdin
│       ├── main.rs
│       ├── connect.rs                  # kbi connect
│       └── server.rs                   # kbi server reset (Phase 2); more server commands later
│
├── scripts/
│   ├── ci.sh                           # fmt, build, clippy, tests, unit checks, ADR headers
│   ├── lint-units.sh, verify-units.sh  # unit lint and systemd-analyze verify
│   ├── check-adr-headers.py            # every amended ADR says so (docs/adr/README.md)
│   ├── spikes/                         # systemd behaviour checks (Appendix A)
│   └── live/                           # live-host checks of a phase, in a disposable VM
│
└── tests/                              # shared fixtures; tests live with their crates
    └── fixtures/
        ├── manifests/
        ├── messages/
        ├── apply-requests/             # valid and hostile typed requests
        └── packages/                   # valid and hostile tar archives
```

---

## 3. Systemd Units

Conventions for every unit in this section:

- **Sockets.** Server sockets are mode 0660, group `kbi-system`, so only the kernel and root can connect. The `kbi-server-*` groups are permission markers and never own a socket. Each kind of component listens in its own directory (ADR-0011 d1).
- **Server I/O.** Servers receive their listening socket as the descriptor named `mcp` (sd_listen_fds). They accept any number of connections, each an independent MCP session, and speak newline-delimited JSON-RPC. Standard input is null; standard output and error go to the journal.
- **Ordering.** Server units are not ordered after the kernel. The kernel uses `Wants=` and `After=` on the system-server sockets, never `Requires=`, so boot never depends on a system server (ADR-0017 d7).
- **Secrets and configuration** arrive through `LoadCredential=` and are read from the credentials directory.
- **Templates.** Installed-server units are rendered by kbi-apply from compiled-in templates (ADR-0008), never written by hand or by policy. Templates use `%i`, never `%I`.
- **Syscalls and limits.** Every server template sets `SystemCallErrorNumber=EPERM` (ADR-0012 d4). `StartLimitIntervalSec=` and `StartLimitBurst=` go in `[Unit]`.
- **CI.** Every shipped unit, and every unit rendered from fixtures, passes `systemd-analyze verify` against an installed tree (`--root=`) or with stub executables. Any warning fails the build (ADR-0012 d20).
- **Identity** (ADR-0020):
  - shared installed servers run as `kbi-mcp-<name>`, created by kbi-apply at install;
  - system servers run as static sysusers.d accounts;
  - per-agent servers and core-fs run as the agent;
  - only the stateless egress proxies use `DynamicUser=yes`.

  Every server template sets the hardening DynamicUser used to force: `ProtectSystem=strict`, `PrivateTmp=yes`, `RemoveIPC=yes`, `NoNewPrivileges=yes`, `RestrictSUIDSGID=yes` and `ProtectHome=`.
- **Root's own changes.** Root may customize any KBI unit with drop-ins, and may grant server accounts access with ordinary tools. kbi-apply never touches drop-ins it did not write, and never reverts such grants (ADR-0008 d18, ADR-0020 d8).

### 3.1 Platform Target

```ini
# /usr/lib/systemd/system/kbi.target
[Unit]
Description=Kernel Bound Intelligence Platform
After=network.target

[Install]
WantedBy=multi-user.target
```

### 3.2 Kernel

```ini
# /usr/lib/systemd/system/kbi-kernel.socket
[Unit]
Description=KBI Kernel Agent Listener
PartOf=kbi.target

[Socket]
ListenStream=/run/kbi/kernel.sock
SocketMode=0660
SocketGroup=kbi-agents
Accept=no
FileDescriptorName=agents
Service=kbi-kernel.service

[Install]
WantedBy=kbi.target
```

```ini
# /usr/lib/systemd/system/kbi-kernel-control.socket
# One-way notifications from kbi-apply (ADR-0009 d12). The kernel accepts only uid 0 peers.
[Unit]
Description=KBI Kernel Control Socket
PartOf=kbi.target

[Socket]
ListenStream=/run/kbi/kernel-control.sock
SocketUser=kbi-kernel
SocketMode=0600
Accept=no
FileDescriptorName=control
Service=kbi-kernel.service

[Install]
WantedBy=kbi.target
```

```ini
# /usr/lib/systemd/system/kbi-kernel.service
[Unit]
Description=KBI Kernel: MCP Message Router
# System servers are optional: ordered after their sockets but never required.
Wants=kbi-policy.socket kbi-registry.socket kbi-sampling.socket kbi-agent-gw.socket
After=kbi-policy.socket kbi-registry.socket kbi-sampling.socket kbi-agent-gw.socket
PartOf=kbi.target

[Service]
Type=notify
NotifyAccess=main
ExecStart=/usr/lib/kbi/kbi-kernel
Sockets=kbi-kernel.socket kbi-kernel-control.socket
# listing caches (ADR-0015 d2)
StateDirectory=kbi/kernel
User=kbi-kernel
# connects to server sockets
Group=kbi-system
# reads sampling profiles (0640 root:kbi-kernel)
SupplementaryGroups=kbi-kernel

# The kernel never controls units. It reads unit state over D-Bus without privilege
# to report failures (ADR-0012 d13, ADR-0017 d10).
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
PrivateNetwork=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
NoNewPrivileges=yes
RestrictSUIDSGID=yes
RestrictAddressFamilies=AF_UNIX
CapabilityBoundingSet=
AmbientCapabilities=
LockPersonality=yes
MemoryDenyWriteExecute=yes
SystemCallFilter=@system-service
SystemCallErrorNumber=EPERM

Restart=on-failure
RestartSec=2
WatchdogSec=30

[Install]
WantedBy=kbi.target
```

The kernel does not own `/run/kbi`. Directories are created by tmpfiles (3.10) and by the socket units, so restarting the kernel cannot remove other components' sockets.

### 3.3 System Servers

System servers are shipped as static units. They are not rendered by kbi-apply. They are socket-activated and connected only when first needed, like any other server (ADR-0017 d7). All four use the shape below: no capabilities, a static service account created by sysusers.d (ADR-0020 d3), and write access only to their own state directory.

```ini
# /usr/lib/systemd/system/kbi-policy.socket
[Unit]
Description=KBI Policy Server Socket
PartOf=kbi.target

[Socket]
ListenStream=/run/kbi/system/policy.sock
SocketMode=0660
SocketGroup=kbi-system
Accept=no
FileDescriptorName=mcp

[Install]
WantedBy=kbi.target
```

```ini
# /usr/lib/systemd/system/kbi-policy.service
[Unit]
Description=KBI Policy Server: typed requests for kbi-apply
BindsTo=kbi-policy.socket

[Service]
Type=simple
ExecStart=/usr/lib/kbi/servers/kbi-policy
StandardInput=null
StandardOutput=journal
StandardError=journal

User=kbi-policy
Group=kbi-policy
StateDirectory=kbi/policy
# may submit requests on the units socket
SupplementaryGroups=kbi-apply-units

ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
RemoveIPC=yes
PrivateDevices=yes
PrivateNetwork=yes
CapabilityBoundingSet=
AmbientCapabilities=
NoNewPrivileges=yes
RestrictSUIDSGID=yes
RestrictAddressFamilies=AF_UNIX
SystemCallFilter=@system-service
SystemCallFilter=~@mount @reboot @swap @raw-io @clock @cpu-emulation @debug @obsolete @privileged
SystemCallErrorNumber=EPERM
MemoryMax=256M
TasksMax=64

Environment=KBI_RING=0
Environment=KBI_SERVER_NAME=policy

Restart=on-failure
RestartSec=1
```

The other system servers differ from policy as follows:

- **registry** (`/run/kbi/system/registry.sock`, user `kbi-registry`). It has no kbi-apply group. It reads staged manifests directly from `/var/lib/kbi/quarantine`, which is 0755 (ADR-0021 d1 and d2).
- **sampling** (`/run/kbi/system/sampling.sock`, user `kbi-sampling`). The shipped unit has no network (ADR-0021 d4 to d8). `kbi sampling configure <provider> [--endpoint <url>]` writes a sampling approval record and the provider credential (`/etc/kbi/credentials/sampling/`). From that record, kbi-apply renders `kbi-sampling.service.d/50-kbi-network.conf`, in one of two forms:
  - **proxied,** for an HTTPS API: the egress allow-list for `kbi-egress@sampling`, plus the runtime directory and socket bind (as in 3.8);
  - **direct,** for a local model server: `PrivateNetwork=no`, with `IPAddressAllow=` for the loopback destination and `IPAddressDeny=any`.

  Known providers are pre-filled; for example, `anthropic` implies `api.anthropic.com:443`. With no provider configured, fallback sampling is unavailable.
- **agent-gateway** (`/run/kbi/system/agent-gw.sock`, user `kbi-agent-gw`). It has no kbi-apply group and only reads: `/etc/kbi/tiers.yaml`, and installed package manifests under `/var/lib/kbi/packages/`, for summaries.

The root CLI may connect directly to system-server sockets for install steps (ADR-0010 d13). The kernel never routes agent requests to tools that change state on system servers (ADR-0009 d11).

### 3.4 kbi-apply

Kbi-apply is the only writer of derived host state:
- unit files and its own drop-ins;
- packages;
- sampling profiles;
- generated shim and egress configuration;
- agent accounts, memberships and `kbi-server-*` groups;
- server accounts (`kbi-mcp-<name>`) and per-agent server templates (ADR-0020).

It runs as root, sandboxed, with no network and no JSON-RPC. Requests arrive on two sockets. Which socket a request arrives on, together with the peer's SO_PEERCRED, decides which request types are allowed (ADR-0008 d11):

| Socket | Peer | Request types |
|---|---|---|
| `apply-units` (0660 root:kbi-apply-units) | policy | typed unit request, typed profile request |
| `apply-admin` (0600 root; peer must be uid 0) | root CLI | stage package (archive passed as an FD), install package, apply agent record, remove agent, uninstall server, rerender |

```ini
# /usr/lib/systemd/system/kbi-apply-units.socket
[Unit]
Description=KBI Apply Helper: requests from policy
PartOf=kbi.target

[Socket]
ListenStream=/run/kbi/apply-units.sock
SocketMode=0660
SocketGroup=kbi-apply-units
Accept=no
FileDescriptorName=units
Service=kbi-apply.service

[Install]
WantedBy=kbi.target
```

```ini
# /usr/lib/systemd/system/kbi-apply-admin.socket
[Unit]
Description=KBI Apply Helper: requests from the root CLI
PartOf=kbi.target

[Socket]
ListenStream=/run/kbi/apply-admin.sock
SocketMode=0600
Accept=no
FileDescriptorName=admin
Service=kbi-apply.service

[Install]
WantedBy=kbi.target
```

```ini
# /usr/lib/systemd/system/kbi-apply.service
[Unit]
Description=KBI Apply Helper: typed host mutation

[Service]
Type=simple
ExecStart=/usr/lib/kbi/kbi-apply
Sockets=kbi-apply-units.socket kbi-apply-admin.socket
StandardInput=null
StandardOutput=journal
StandardError=journal

CapabilityBoundingSet=CAP_CHOWN CAP_DAC_OVERRIDE CAP_FOWNER CAP_SETUID CAP_SETGID

ProtectSystem=strict
# shadow-utils back end, the default (ADR-0022 d4, d6). With the userdb back end,
# platform install narrows /etc to /etc/userdb /etc/systemd/system /etc/kbi.
# /home is the home base directory from useradd's defaults, so kbi-apply can
# create home directories (ADR-0014 d14).
ReadWritePaths=/etc /var/lib/kbi /home
ProtectHome=no
PrivateTmp=yes
PrivateDevices=yes
PrivateNetwork=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
NoNewPrivileges=yes
RestrictSUIDSGID=yes
RestrictAddressFamilies=AF_UNIX
LockPersonality=yes
MemoryDenyWriteExecute=yes
SystemCallFilter=@system-service
SystemCallErrorNumber=EPERM
MemoryMax=256M
TasksMax=32

Restart=on-failure
RestartSec=1
```

```ini
# /usr/lib/systemd/system/kbi-apply-boot.service
# Applies agent records at boot (ADR-0009 d7).
[Unit]
Description=KBI Apply Helper: apply agent records at boot
Before=kbi-kernel.service
PartOf=kbi.target

[Service]
Type=oneshot
ExecStart=/usr/lib/kbi/kbi-apply --apply-records
# Same sandbox as kbi-apply.service.

[Install]
WantedBy=kbi.target
```

**What kbi-apply does with a request** (ADR-0008):

1. **Parsing.** Requests are parsed strictly: unknown fields are rejected, a request is at most 64 KiB, and control characters are refused in every string.
2. **Checking.** Every field is checked against its grammar, the compiled-in ring floor, and the approval record (or the agent record, for core-fs drop-ins). A request that exceeds either is rejected in full, with reasons, and never clamped.
3. **Ring floors:**
   - Every non-root server identity: `ProtectSystem=strict`, `PrivateTmp=yes`, `RemoveIPC=yes`, `NoNewPrivileges=yes`, `RestrictSUIDSGID=yes`, and `ProtectHome=yes` (shared) or `ProtectHome=tmpfs` (per-agent). The identity is the server's own account or the agent's account (ADR-0020 d6).
   - Ring 2 adds: no network, an empty capability set, the strict syscall filter, and `home_access` at most `read-only`.
   - Ring 1 adds a syscall filter.
   - Ring 0 for a package: only with a Ring 0 grant in the approval record.
   - Capabilities come from the closed set, within the approval, at Ring 0 and Ring 1 (ADR-0028 d3).
   - Path grants are rendered as `BindPaths=` and `BindReadOnlyPaths=`. A directory the template would make inaccessible, with a grant at or beneath it, is hidden with an empty read-only tmpfs instead: a shared server gets `ProtectHome=tmpfs`, and a Ring 2 server gets `TemporaryFileSystem=<directory>:ro` in place of that `InaccessiblePaths=` entry (ADR-0028 d1, d2).
4. **Rendering.** Units are rendered from compiled-in templates. Templates decide which directives exist; fields only supply values, through per-directive encoders:
   - command lines use systemd quoting, with `%` written as `%%` and `$` as `$$`;
   - `Environment=` values are quoted;
   - paths are re-checked before emission;
   - a control character, or a quote or backslash in an executable path (which systemd refuses), is refused rather than written (ADR-0029 d3, d8).

   `ExecStart` is always the package's entry file or `kbi-shim`, never with a prefix.
5. **Verification.** `systemd-analyze verify` runs on the rendered units against the installed tree. A failure, or any warning about a rendered unit, blocks the install. Warnings about other units on the host are not kbi-apply's to judge and are ignored (ADR-0029 d9).
6. **Writing.** Files are written atomically (`O_NOFOLLOW`, then rename), followed by `daemon-reload`. The accepted request and a hash of each written file are stored in `/var/lib/kbi/apply/`.
7. **Root's changes.** A generated file that root edited is saved as `<file>.kbi-saved-<timestamp>` and regenerated. Drop-ins kbi-apply did not write are never touched.
8. **Re-rendering.** `rerender` re-applies all stored requests after a platform upgrade. A request that no longer passes leaves the old unit in place and is reported.
9. **Notification.** The kernel is notified on the control socket after any change that affects it.
10. **Audit.** Every request, accepted or rejected, is appended to `/var/lib/kbi/audit/apply.log`, with the reply's result when it has one, such as a staged archive's digest (ADR-0043 d14).

### 3.5 Per-agent core-fs

Core-fs runs once per agent, as that agent's account, so filesystem authority is ordinary Unix permissions plus this sandbox. Instances are enabled and disabled by kbi-apply when agents are added and removed. They start on demand.

```ini
# /usr/lib/systemd/system/kbi-core-fs@.socket
[Unit]
Description=KBI core-fs socket: agent %i
PartOf=kbi.target

[Socket]
ListenStream=/run/kbi/agents/%i/core-fs.sock
SocketMode=0660
SocketGroup=kbi-system
DirectoryMode=0755
Accept=no
FileDescriptorName=mcp

[Install]
WantedBy=kbi.target
```

```ini
# /usr/lib/systemd/system/kbi-core-fs@.service
[Unit]
Description=KBI core-fs: agent %i
BindsTo=kbi-core-fs@%i.socket

[Service]
Type=simple
ExecStart=/usr/lib/kbi/servers/kbi-core-fs
StandardInput=null
StandardOutput=journal
StandardError=journal

# Runs as the agent's own account and primary group. Commands stay in this cgroup.
User=%i
KillMode=control-group

# --- Filesystem: the account's home (bound in by the drop-in), all else read-only ---
ProtectSystem=strict
ProtectHome=tmpfs
PrivateTmp=yes
PrivateDevices=yes
ProtectProc=invisible
ProcSubset=pid
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes

# --- Network: mode "none" unless the drop-in sets another mode ---
PrivateNetwork=yes
RestrictAddressFamilies=AF_UNIX

# --- No privileges ---
CapabilityBoundingSet=
AmbientCapabilities=
NoNewPrivileges=yes
RestrictSUIDSGID=yes
SystemCallFilter=@system-service
SystemCallFilter=~@mount @reboot @swap @raw-io @clock @cpu-emulation @debug @obsolete @privileged
SystemCallErrorNumber=EPERM

# --- Default limits (the agent record may override) ---
MemoryMax=2G
MemoryHigh=1536M
CPUQuota=100%
TasksMax=256

Environment=KBI_ROLE=agent-fs
Environment=KBI_SERVER_NAME=core-fs
Environment=KBI_AGENT=%i

Restart=on-failure
RestartSec=1
```

kbi-apply renders a drop-in from the agent record (sections 9.3 and 10.2).
- **Home directory.** It is resolved through NSS and bound in (ADR-0014 d10 and d11).
- **Path grants** are rendered as binds, because `ProtectHome=tmpfs` hides anything under `/home` that is not bound.
- **Network modes** (ADR-0016) are rendered as shown below.

```ini
# /etc/systemd/system/kbi-core-fs@alice.service.d/50-kbi-agent.conf
# GENERATED BY kbi-apply FROM /etc/kbi/agents/alice.toml. Regenerated on every apply;
# edits are saved beside this file and replaced. Put lasting changes in another drop-in.
[Service]
WorkingDirectory=/home/alice
Environment=HOME=/home/alice
BindPaths=/home/alice
BindPaths=/srv/projects/webapp
BindReadOnlyPaths=/srv/reference
MemoryMax=4G
MemoryHigh=3G
TasksMax=512

# network: full (default for an adopted account)
PrivateNetwork=no
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
```

For `network: proxied`, the network section of the drop-in instead reads:

```ini
# network: proxied (hosts in /etc/kbi/generated/agents/claude/egress.toml)
RuntimeDirectory=kbi-core-fs-claude
BindReadOnlyPaths=/run/kbi/egress/agents/claude.sock:/run/kbi-core-fs-claude/egress.sock
Requires=kbi-agent-egress@claude.socket
After=kbi-agent-egress@claude.socket
```

(`Requires=` and `After=` are rendered into a `[Unit]` section of the same drop-in.) The private network namespace stays in place. Core-fs runs a loopback relay to the egress socket and sets `HTTPS_PROXY`, `HTTP_PROXY` and `NO_PROXY` for every command it executes. Commands that ignore those variables have no network.

**Root agents** get an instance-specific unit file that takes precedence over the template. It has no sandbox (ADR-0014 d12) and no network mode (ADR-0016 d4):

```ini
# /etc/systemd/system/kbi-core-fs@root.service   (rendered by kbi-apply)
[Unit]
Description=KBI core-fs: root agent
BindsTo=kbi-core-fs@root.socket

[Service]
Type=simple
ExecStart=/usr/lib/kbi/servers/kbi-core-fs
User=root
StandardInput=null
StandardOutput=journal
StandardError=journal
Environment=KBI_ROLE=agent-fs
Environment=KBI_SERVER_NAME=core-fs
Environment=KBI_AGENT=root
Restart=on-failure
RestartSec=1
```

### 3.6 Egress Proxies

Servers and agents in proxied mode have a private network namespace and no direct route out. Their only path is their own kbi-egress instance, reached through a socket bound into the unit's runtime directory (ADR-0012 d1). The proxy:
- supports CONNECT only, with no TLS interception;
- enforces the host and port allow-list;
- resolves names itself;
- refuses the non-public address ranges below, unless the approval record (or the agent record, for agent egress) names the destination together with an approved address range, and the resolved address falls inside that range (ADR-0021 d9 to d11);
- normalizes IPv4-mapped and IPv4-compatible IPv6 addresses before checking;
- logs every connection to the journal.

```ini
# /usr/lib/systemd/system/kbi-egress@.socket
[Unit]
Description=KBI egress proxy socket: server %i
PartOf=kbi.target

[Socket]
ListenStream=/run/kbi/egress/servers/%i.sock
# The parent directory is 0700 root: the socket is reachable only through
# the bind mount in the owning unit.
SocketMode=0666
Accept=no
FileDescriptorName=egress

[Install]
WantedBy=kbi.target
```

```ini
# /usr/lib/systemd/system/kbi-egress@.service
[Unit]
Description=KBI egress proxy: server %i
BindsTo=kbi-egress@%i.socket

[Service]
Type=simple
ExecStart=/usr/lib/kbi/kbi-egress --server %i
LoadCredential=egress.toml:/etc/kbi/generated/servers/%i/egress.toml
StandardInput=null
StandardOutput=journal
StandardError=journal

DynamicUser=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
CapabilityBoundingSet=
AmbientCapabilities=
NoNewPrivileges=yes
RestrictSUIDSGID=yes
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
SystemCallFilter=@system-service @network-io
SystemCallFilter=~@mount @reboot @swap @raw-io @clock @cpu-emulation @debug @obsolete @privileged
SystemCallErrorNumber=EPERM

# Defence in depth behind the proxy's own checks (ADR-0012 d14, d15).
IPAddressDeny=0.0.0.0/8 10.0.0.0/8 100.64.0.0/10 127.0.0.0/8 169.254.0.0/16 172.16.0.0/12
IPAddressDeny=192.0.0.0/24 192.0.2.0/24 192.168.0.0/16 198.18.0.0/15 198.51.100.0/24
IPAddressDeny=203.0.113.0/24 224.0.0.0/4 240.0.0.0/4
IPAddressDeny=::/128 ::1/128 fe80::/10 fc00::/7 ff00::/8 2001:db8::/32
IPAddressDeny=64:ff9b::/96 64:ff9b:1::/48 ::ffff:0:0/96
# The systemd-resolved stub, the proxy's only DNS path (required, ADR-0024).
IPAddressAllow=127.0.0.53/32
# kbi-apply adds IPAddressAllow= lines in a drop-in for the ranges approved for
# private destinations ({host, port, range}; ADR-0021 d10).

MemoryMax=128M
TasksMax=64

Restart=on-failure
RestartSec=2
```

The agent template `kbi-agent-egress@.{socket,service}` is identical, except for:
- the socket path, `/run/kbi/egress/agents/%i.sock`;
- the command, `kbi-egress --agent %i`;
- the credential source, `/etc/kbi/generated/agents/%i/egress.toml`.

Its private-destination ranges come from the agent record.

| Category | IPv4 | IPv6 |
|---|---|---|
| Unspecified, loopback, link-local | `0.0.0.0/8`, `127.0.0.0/8`, `169.254.0.0/16` | `::/128`, `::1/128`, `fe80::/10` |
| Private, unique local | `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16` | `fc00::/7` |
| Carrier-grade NAT, benchmarking | `100.64.0.0/10`, `198.18.0.0/15` | none |
| Multicast, reserved, broadcast | `224.0.0.0/4`, `240.0.0.0/4`, `255.255.255.255/32` | `ff00::/8` |
| Documentation | `192.0.2.0/24`, `198.51.100.0/24`, `203.0.113.0/24` | `2001:db8::/32` |
| IETF protocol assignments | `192.0.0.0/24` | none |
| Translation and mapping | none | `64:ff9b::/96`, `64:ff9b:1::/48`, `::ffff:0:0/96` |

### 3.7 Installed Server: Ring 1, socket transport, direct network

This is the common desktop case: a database on `localhost`. The server runs as its own service account, `kbi-mcp-postgres`, which kbi-apply creates at install (ADR-0020 d2). Package files live in a root-owned, digest-named directory that the server cannot modify. Writable state is separate, owned by the account. The units below are exactly what kbi-apply renders for this request (`apply/tests/golden/`), with digests shortened here for readability. Every server receives its config file through `LoadCredential=`; the CLI writes it at install, empty when the package declares no keys (ADR-0029 d1).

```ini
# /etc/systemd/system/kbi-mcp-postgres.socket
# GENERATED BY kbi-apply
# Edits are saved beside this file and replaced; put lasting changes in a drop-in.
[Unit]
Description=KBI MCP Server Socket: postgres
PartOf=kbi.target

[Socket]
ListenStream=/run/kbi/servers/postgres.sock
SocketMode=0660
SocketGroup=kbi-system
Accept=no
FileDescriptorName=mcp

[Install]
WantedBy=kbi.target
```

```ini
# /etc/systemd/system/kbi-mcp-postgres.service
# GENERATED BY kbi-apply
# From the typed shared request for postgres 2.1.0 (digest sha256:9c1e…),
# ring 1, transport socket, network direct.
# Edits are saved beside this file and replaced; put lasting changes in a drop-in.
[Unit]
Description=KBI MCP Server: postgres
BindsTo=kbi-mcp-postgres.socket

[Service]
Type=simple
ExecStart="/var/lib/kbi/packages/postgres/9c1e…/bin/mcp-postgres"
LoadCredential=config:/etc/kbi/config/postgres/config
Environment=KBI_CONFIG=%d/config
StandardInput=null
StandardOutput=journal
StandardError=journal
# --- Identity (ADR-0020) ---
User=kbi-mcp-postgres
Group=kbi-mcp-postgres
StateDirectory=kbi/servers/postgres
StateDirectoryMode=0700
# --- Filesystem ---
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
PrivateMounts=yes
RemoveIPC=yes
# --- Network: direct; addresses only, ports are not filtered here ---
PrivateNetwork=no
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
IPAddressAllow=127.0.0.1/32 ::1/128
IPAddressDeny=any
# --- Privileges ---
CapabilityBoundingSet=
AmbientCapabilities=
NoNewPrivileges=yes
RestrictSUIDSGID=yes
SystemCallFilter=@system-service
SystemCallFilter=~@mount @reboot @swap @raw-io @clock @cpu-emulation @debug @obsolete @privileged
SystemCallErrorNumber=EPERM
# --- Limits ---
MemoryMax=1G
MemoryHigh=768M
CPUQuota=50%
TasksMax=64
# --- Environment ---
Environment=KBI_RING=1
Environment=KBI_SERVER_NAME=postgres
# --- Restart ---
Restart=on-failure
RestartSec=3
```

With `resolver: system` in direct mode, kbi-apply adds `IPAddressAllow=127.0.0.53/32`, so hostnames resolve through systemd-resolved (ADR-0012 d8). With `resolver: none`, the default, direct-mode servers use literal addresses. systemd-resolved itself is a platform requirement, because every egress proxy resolves through its stub (ADR-0024).

Because the server is a real account, root can grant it access with ordinary tools. For example, PostgreSQL peer authentication over the database's Unix socket can use a database role named `kbi-mcp-postgres`.

### 3.8 Installed Server: Ring 1, remote HTTP via kbi-shim, proxied network

No local server process runs. The shim connects to the remote endpoint as a Streamable HTTP client through the server's egress proxy, holding one remote session per kernel connection. It sends the negotiated `MCP-Protocol-Version` on every request after `initialize` (ADR-0018 d14). The socket unit has the same shape as in 3.7.

```ini
# /etc/systemd/system/kbi-mcp-github.service
# GENERATED BY kbi-apply
# From the typed shared request for github 1.4.0 (digest sha256:41d7…),
# ring 1, transport http-remote, network proxied.
# Edits are saved beside this file and replaced; put lasting changes in a drop-in.
[Unit]
Description=KBI MCP Server: github
BindsTo=kbi-mcp-github.socket
Requires=kbi-egress@github.socket
After=kbi-egress@github.socket

[Service]
Type=simple
ExecStart=/usr/lib/kbi/kbi-shim --config %d/shim.toml
LoadCredential=shim.toml:/etc/kbi/generated/servers/github/shim.toml
LoadCredential=config:/etc/kbi/config/github/config
LoadCredential=oauth:/etc/kbi/credentials/github/oauth
Environment=KBI_CONFIG=%d/config
StandardInput=null
StandardOutput=journal
StandardError=journal
# --- Identity (ADR-0020) ---
User=kbi-mcp-github
Group=kbi-mcp-github
StateDirectory=kbi/servers/github
StateDirectoryMode=0700
# --- Filesystem ---
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
PrivateMounts=yes
RemoveIPC=yes
# --- Network: proxied; no direct route, only the egress socket ---
PrivateNetwork=yes
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
RuntimeDirectory=kbi-mcp-github
BindReadOnlyPaths=/run/kbi/egress/servers/github.sock:/run/kbi-mcp-github/egress.sock
# --- Privileges ---
CapabilityBoundingSet=
AmbientCapabilities=
NoNewPrivileges=yes
RestrictSUIDSGID=yes
SystemCallFilter=@system-service
SystemCallFilter=~@mount @reboot @swap @raw-io @clock @cpu-emulation @debug @obsolete @privileged
SystemCallErrorNumber=EPERM
# --- Limits ---
MemoryMax=512M
MemoryHigh=384M
CPUQuota=25%
TasksMax=32
# --- Environment ---
Environment=KBI_RING=1
Environment=KBI_SERVER_NAME=github
# --- Restart ---
Restart=on-failure
RestartSec=3
```

The egress allow-list for github is the approval's `hosts` plus its `auth_hosts` (the authorization server and token endpoint recorded by `kbi server auth`, ADR-0016 d5 and d6). The shim:
- uses the stored rotated token when it derives from the current seed credential;
- otherwise starts from the seed and discards the stored token (ADR-0016 d8).

### 3.9 Installed Server: Ring 2, stdio via kbi-shim

An unmodified stdio server runs as a child of the shim, one child per kernel connection, inside the same sandbox and cgroup. The unit's limits therefore cap all children together.

```ini
# /etc/systemd/system/kbi-mcp-sketchybot.service
# GENERATED BY kbi-apply
# From the typed shared request for sketchybot 0.3.1 (digest sha256:b07a…),
# ring 2, transport stdio, network none.
# Edits are saved beside this file and replaced; put lasting changes in a drop-in.
[Unit]
Description=KBI MCP Server: sketchybot
BindsTo=kbi-mcp-sketchybot.socket
StartLimitIntervalSec=60
StartLimitBurst=3

[Service]
Type=simple
ExecStart=/usr/lib/kbi/kbi-shim --config %d/shim.toml
LoadCredential=shim.toml:/etc/kbi/generated/servers/sketchybot/shim.toml
LoadCredential=config:/etc/kbi/config/sketchybot/config
Environment=KBI_CONFIG=%d/config
StandardInput=null
StandardOutput=journal
StandardError=journal
# --- Identity (ADR-0020) ---
User=kbi-mcp-sketchybot
Group=kbi-mcp-sketchybot
StateDirectory=kbi/sandbox/sketchybot
StateDirectoryMode=0700
# --- Filesystem ---
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
PrivateMounts=yes
RemoveIPC=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
PrivateUsers=yes
TemporaryFileSystem=/var:ro
BindReadOnlyPaths="/var/lib/kbi/packages/sketchybot/b07a…"
InaccessiblePaths=/root /boot /srv
# --- Network: none ---
PrivateNetwork=yes
RestrictAddressFamilies=AF_UNIX
# --- Privileges ---
CapabilityBoundingSet=
AmbientCapabilities=
NoNewPrivileges=yes
RestrictSUIDSGID=yes
SystemCallFilter=@system-service
SystemCallFilter=~@mount @reboot @swap @raw-io @clock @cpu-emulation
SystemCallFilter=~@debug @obsolete @privileged @resources
SystemCallErrorNumber=EPERM
# --- Limits ---
MemoryMax=256M
MemoryHigh=192M
CPUQuota=10%
TasksMax=64
LimitNOFILE=256
# --- Environment ---
Environment=KBI_RING=2
Environment=KBI_SERVER_NAME=sketchybot
# --- Restart ---
Restart=on-failure
RestartSec=5
```

When a path grant lies beneath `/root`, `/boot` or `/srv`, that directory is mounted as an empty read-only tmpfs instead of being listed in `InaccessiblePaths=`, and the grant is bound into it (ADR-0028 d2).

Ring 2 does not hide `/etc`. `ProtectSystem=strict` makes it read-only, and the server account cannot read anything that is not world-readable, including KBI's own 0600 files (ADR-0012 d6). Ring 2 is tested with real Node and Python stdio servers (ADR-0012 d7). How `TemporaryFileSystem=/var:ro` interacts with `StateDirectory=` and the package bind is a verification item (Appendix A).

### 3.10 Runtime directories and platform accounts

```
# /usr/lib/tmpfiles.d/kbi.conf
d /run/kbi                 0755 root root -
d /run/kbi/system          0755 root root -
d /run/kbi/servers         0755 root root -
d /run/kbi/agents          0755 root root -
d /run/kbi/egress          0700 root root -
d /run/kbi/egress/servers  0700 root root -
d /run/kbi/egress/agents   0700 root root -
```

```
# /usr/lib/sysusers.d/kbi.conf   (ADR-0009 d16)
u kbi-kernel       - "KBI kernel"
g kbi-system       -
g kbi-agents       -
g kbi-exec         -
g kbi-apply-units  -
m kbi-kernel kbi-system
# System-server accounts (ADR-0020 d3)
u kbi-policy       - "KBI policy server"
u kbi-registry     - "KBI registry server"
u kbi-sampling     - "KBI sampling server"
u kbi-agent-gw     - "KBI agent-gateway server"
```

### 3.11 Installed Server: per-agent instancing

A package approved with `instancing: per-agent` runs once per agent, as that agent's account, like an application (ADR-0020 d12 to d16). kbi-apply renders a template pair once per server. It enables an instance for each agent whose record lists the server, and disables it when the server leaves the record or the agent is removed. Each agent's session reaches its own instance, so no session cap applies.

```ini
# /etc/systemd/system/kbi-mcp-notes@.socket
# GENERATED BY kbi-apply
# Edits are saved beside this file and replaced; put lasting changes in a drop-in.
[Unit]
Description=KBI MCP Server Socket: notes, agent %i
PartOf=kbi.target

[Socket]
ListenStream=/run/kbi/agents/%i/notes.sock
SocketMode=0660
SocketGroup=kbi-system
DirectoryMode=0755
Accept=no
FileDescriptorName=mcp

[Install]
WantedBy=kbi.target
```

```ini
# /etc/systemd/system/kbi-mcp-notes@.service
# GENERATED BY kbi-apply
# From the typed per-agent request for notes 0.9.0 (digest sha256:77ab…),
# ring 1, transport stdio, network none, home_access read-write.
# Edits are saved beside this file and replaced; put lasting changes in a drop-in.
[Unit]
Description=KBI MCP Server: notes, agent %i
BindsTo=kbi-mcp-notes@%i.socket

[Service]
Type=simple
ExecStart=/usr/lib/kbi/kbi-shim --config %d/shim.toml
LoadCredential=shim.toml:/etc/kbi/generated/servers/notes/shim.toml
LoadCredential=config:/etc/kbi/config/notes/config
Environment=KBI_CONFIG=%d/config
StandardInput=null
StandardOutput=journal
StandardError=journal
# --- Identity (ADR-0020) ---
User=%i
StateDirectory=kbi/per-agent/notes/%i
StateDirectoryMode=0700
# --- Filesystem ---
ProtectSystem=strict
ProtectHome=tmpfs
PrivateTmp=yes
PrivateDevices=yes
PrivateMounts=yes
RemoveIPC=yes
# --- Network: none ---
PrivateNetwork=yes
RestrictAddressFamilies=AF_UNIX
# --- Privileges ---
CapabilityBoundingSet=
AmbientCapabilities=
NoNewPrivileges=yes
RestrictSUIDSGID=yes
SystemCallFilter=@system-service
SystemCallFilter=~@mount @reboot @swap @raw-io @clock @cpu-emulation @debug @obsolete @privileged
SystemCallErrorNumber=EPERM
# --- Limits ---
MemoryMax=512M
MemoryHigh=384M
CPUQuota=50%
TasksMax=64
# --- Environment ---
Environment=KBI_RING=1
Environment=KBI_SERVER_NAME=notes
Environment=KBI_AGENT=%i
# --- Restart ---
Restart=on-failure
RestartSec=3
```

```ini
# /etc/systemd/system/kbi-mcp-notes@alice.service.d/50-kbi-agent.conf
# GENERATED BY kbi-apply: home resolved through NSS (ADR-0014 d10)
[Service]
WorkingDirectory=/home/alice
Environment=HOME=/home/alice
# home_access read-write; read-only uses BindReadOnlyPaths=
BindPaths=/home/alice
```

Notes on per-agent instances:
- **`home_access`:** `none` binds nothing, `read-only` uses `BindReadOnlyPaths=`, and `read-write` uses `BindPaths=`. Ring 2 allows only `none` or `read-only`.
- **Root agents:** a root agent's instance runs as root, with the same sandbox (ADR-0020 d15).
- **Network:** in proxied mode, every instance binds the server's single `kbi-egress@notes` socket.

---

## 4. KBI Package Manifest

Every package includes a `kbi-manifest.yaml` at its root. A package is distributed as a tar archive (section 10.4). The manifest says what the server *requests*. Root's approval record says what is *granted*. Policy builds requests from both, and kbi-apply checks them against the approval.

Naming rules (ADR-0004, ADR-0011, ADR-0013):

- **Server names** (the manifest `name`): lowercase letters and digits with single internal hyphens, starting with a letter, at most 20 characters, no underscores.
  - Names must be unique. `policy`, `registry`, `sampling`, `agent-gw` and `core-fs` belong to the shipped servers.
  - One instance per package.
- **Tool and prompt names** may be any name MCP allows. On the wire a tool is `<server>__<name>`. Names that are not in `[A-Za-z0-9_-]`, or do not fit `max_wire_name`, are mapped deterministically, never excluded (section 13.3). The install review shows every mapped name.

### 4.1 Full Manifest

```yaml
# kbi-manifest.yaml. Required fields are marked [REQUIRED].

# ── Package identity ──────────────────────────────────────
name: postgres                          # [REQUIRED] server name (rules above)
version: 2.1.0                          # [REQUIRED] semver
description: >                          # [REQUIRED] one line; the namespace summary shown
  PostgreSQL query, schema inspection, and LLM-assisted analysis.
                                        #   in KBI instructions (single line, ≤120 chars)
author: KBI Community
license: MIT
homepage: https://github.com/kbi-community/mcp-postgres
repository: https://github.com/kbi-community/mcp-postgres

# ── Runtime ───────────────────────────────────────────────
runtime:
  type: binary                          # binary | node | python | remote
  entry: bin/mcp-postgres               # relative path inside the package; omitted for remote
  node_version: ">=20"                  # type: node only
  python_version: ">=3.11"              # type: python only
  transport: socket                     # [REQUIRED] socket | stdio | http
                                        #   socket: native sd_listen_fds server (many sessions)
                                        #   stdio:  unmodified stdio server behind kbi-shim
                                        #   http:   Streamable HTTP, local or remote, behind kbi-shim
  http:                                 # transport: http only
    mode: remote                        # local | remote
    endpoint: ""                        # remote: URL. https:// uses proxied mode;
                                        #   plain http:// requires direct mode (ADR-0016 d10)
    local_port: 0                       # local: loopback port inside the sandbox
    path: /mcp                          # local: endpoint path
  instancing: shared                    # shared | per-agent (ADR-0020). per-agent: one instance
                                        #   per agent, running as that agent's account

# ── Trust and security (requests; root approves) ─────────
trust:
  minimum_ring: 1                       # [REQUIRED] 1 or 2. Ring 0 only if root grants it.
  network:
    mode: direct                        # [REQUIRED] none | direct | proxied
                                        #   none:    no network (the only mode at Ring 2)
                                        #   direct:  address ranges and ports; Ring 1 and above
                                        #   proxied: private namespace + kbi-egress; https only
    destinations:                       # direct: address ranges
      - "127.0.0.1/32"
      - "::1/128"
    ports: [5432]                       # direct: documented destination ports
    protocols: [tcp]
    resolver: none                      # direct: none | system (allows the resolved stub)
    hosts: []                           # proxied: exact "host:port" pairs
  filesystem:
    state: true                         # persistent state directory
    state_size_estimate: 50M
    extra_read_paths: []
    extra_write_paths: []
  home_access: none                     # per-agent only: none | read-only | read-write
  capabilities: []                      # Linux capabilities requested (Rings 0 and 1, never Ring 2)
  syscall_extras: []                    # extra syscall groups from the closed set

# ── Authentication (remote servers) ──────────────────────
# Consent is a root action (kbi server auth <name>); agents and servers never start it.
auth:
  type: none                            # none | bearer | oauth
  credential: ""                        # credential name under /etc/kbi/credentials/<server>/

# ── MCP ───────────────────────────────────────────────────
mcp:
  protocol_version: "2025-11-25"
  correlation: echo                     # echo | none (default none). Native servers built on
                                        #   the kbi-server crate echo dev.kbi/relatedRequestId.
  tools_list_changed: true
  resources_list_changed: false
  prompts_list_changed: false
  resources_subscribe: false

# ── Tools (optional; for review and for naming sampling and elicitation scope) ──
# Tool schemas come from the live server (ADR-0015). Do not declare arguments here.
tools:
  - name: query
    description: "Execute a read-only SQL query."
  - name: list_tables
    description: "List tables with row counts."
  - name: describe_table
    description: "Show columns, types and constraints for a table."
  - name: analyze
    description: "Run a query and use an LLM to analyze the results."
    sampling: true
  - name: explain
    description: "Explain a table's schema and relationships in natural language."
    sampling: true

# ── Sampling (only if any tool declares sampling: true) ──
sampling:
  tools_requiring_sampling: [analyze, explain]
  limits:
    max_tokens_per_call: 2000
    max_rounds_per_invocation: 3
    max_concurrent_sampling: 1          # per agent and server
  tool_use_in_sampling:
    allowed: false                      # when false, tool_use blocks are rejected
    own_tools_only: true                # maximum scope; cross-server tool use is never allowed
  content_inspection:
    allow_system_prompt: true
    max_message_length: 10000
  purpose: >                            # shown to root at install
    The analyze and explain tools use sampling to interpret query results.
    The LLM sees only query results and the user's question.

# ── Elicitation (only if any tool declares elicitation: true) ──
elicitation:
  tools_requiring_elicitation: []
  purpose: ""

# ── Resources ─────────────────────────────────────────────
resources:
  - uri: "skill://postgres/SKILL.md"    # [REQUIRED] usage guide, served by read_skill
    name: "Postgres MCP Skill Guide"
    mime_type: text/markdown

# ── Prompts (optional; descriptive only) ─────────────────
prompts:
  - name: audit_report
    description: "Security audit of database access patterns."

# ── Configuration ─────────────────────────────────────────
# Values are entered by root at install, stored in /etc/kbi/config/<name>/config (0600 root,
# written for every server, empty without keys),
# and delivered as a credential; the server reads the file named by $KBI_CONFIG.
config:
  - key: DATABASE_URL
    description: "PostgreSQL connection string, e.g. postgres://localhost:5432/app"
    required: true
    secret: true
  - key: MAX_ROWS
    description: "Maximum rows any query can return."
    required: false
    default: "1000"
```

The `confirmation` block from Revision 2 is not part of the schema. The kernel cannot enforce sampling confirmation, and a profile field without an enforcement test is not shipped (ADR-0018 d10). This is an open item (section 5).

### 4.2 Minimal Manifest (Ring 2, stdio, no network)

```yaml
name: word-counter
version: 1.0.0
description: "Count words, lines, and characters in text."
author: somebody
license: MIT

runtime:
  type: node
  entry: index.js
  transport: stdio

trust:
  minimum_ring: 2
  network:
    mode: none
  filesystem:
    state: false
  capabilities: []

mcp:
  protocol_version: "2025-11-25"        # correlation defaults to none

resources:
  - uri: "skill://word-counter/SKILL.md"
    name: "Word Counter Guide"
    mime_type: text/markdown
```

### 4.3 Remote HTTP Manifest (Ring 1, proxied, OAuth)

```yaml
name: github
version: 1.4.0
description: "GitHub issues, pull requests, and repository search."
author: somebody
license: MIT

runtime:
  type: remote
  transport: http
  http:
    mode: remote
    endpoint: https://mcp.example.com/mcp

trust:
  minimum_ring: 1
  network:
    mode: proxied
    hosts:
      - "mcp.example.com:443"           # authorization hosts are discovered by
                                        #   kbi server auth and recorded as auth_hosts
  filesystem:
    state: true                         # holds rotated tokens
  capabilities: []

auth:
  type: oauth
  credential: oauth

mcp:
  protocol_version: "2025-11-25"
  tools_list_changed: true              # HTTP servers count as correlation: echo,
                                        #   because the shim supplies the request ID

resources:
  - uri: "skill://github/SKILL.md"
    name: "GitHub MCP Skill Guide"
    mime_type: text/markdown
```

---

## 5. Sampling and Elicitation Profile

**How a profile is made.**
- **Writer:** for each server, policy builds a typed profile request from the manifest, the ring defaults and the approved values. kbi-apply checks it against the approval's sampling and elicitation scope and writes `/etc/kbi/sampling/<server>.json` (0640 root:kbi-kernel, ADR-0010 d3).
- **Loading:** the kernel loads profiles at startup and reloads them when kbi-apply notifies it.
- **Names:** tool names in the profile are the server's own original names, not wire names.

**Rules that apply to every profile.**
- **Fields:** every field has an enforcement test in the kernel. A field without one is not shipped (ADR-0018 d10).
- **Undeclared tools:** a tool that the approval does not name receives no sampling or elicitation (ADR-0015 d6).

```json
// /etc/kbi/sampling/postgres.json
// WRITTEN BY kbi-apply from policy's request, within /etc/kbi/approvals/postgres.yaml
{
  "server": "postgres",
  "ring": 1,
  "sampling_enabled": true,

  "tools_with_sampling": {
    "analyze": { "purpose": "Interpret query results", "max_tokens": 2000, "max_rounds": 3 },
    "explain": { "purpose": "Explain schemas",         "max_tokens": 2000, "max_rounds": 3 }
  },

  "limits": {
    "max_tokens_per_call": 2000,
    "max_rounds_per_invocation": 3,
    "max_concurrent": 1,
    "session_token_budget": null
  },

  "tool_use_policy": {
    "allowed_in_response": false,
    "scope": "own_only",
    "cross_service": "never"
  },

  "content_policy": {
    "system_prompt_allowed": true,
    "max_message_chars": 10000
  },

  "elicitation_enabled": false,
  "tools_with_elicitation": {}
}
```

How each field is enforced:

| Field | Enforcement |
|---|---|
| `tools_with_sampling`, `tools_with_elicitation` | The originating tool, found through attribution (13.2), must be listed. |
| `max_rounds`, `max_rounds_per_invocation` | Counted per originating request. |
| `max_tokens`, `max_tokens_per_call`, `session_token_budget` | Counted per agent identity and server (ADR-0007 d20). |
| `max_concurrent` | Per agent and server (ADR-0018 d8). |
| `allowed_in_response` | When false, a sampling request containing `tool_use` blocks is rejected (ADR-0018 d7). |
| `scope`, `cross_service` | Tools offered in sampling must belong to the originating server. They are looked up in the routing table, never by splitting names (ADR-0018 d11). |
| `system_prompt_allowed`, `max_message_chars` | Checked on every relayed sampling request. |

A Ring 2 server's profile disables both sampling and elicitation unless root overrides it in the approval record:

```json
// /etc/kbi/sampling/sketchybot.json
{
  "server": "sketchybot",
  "ring": 2,
  "sampling_enabled": false,
  "elicitation_enabled": false
}
```

Precedence: ring defaults and compiled-in floors win over the manifest. The approval record can widen only as far as the ring floor allows. The manifest can only request.

Open (ADR-0007): **confirmation.** MCP leaves human review of sampling to the client, so the kernel cannot enforce a "confirmation required" setting, and the non-standard `_meta` hint is not a mechanism. The options are:
- drop the field entirely;
- require agents that declare a KBI confirmation capability;
- route such requests through the sampling server's own approval.

This will be decided with the sampling server design.

---

## 6. Configuration

### 6.1 kernel.toml

```toml
# /etc/kbi/kernel.toml
# Unknown keys produce a startup warning, not a failure; kbi doctor reports them (ADR-0018 d13).
# Socket paths are fixed by the platform and are not configurable (ADR-0011 d2).

[kernel]
log_level = "info"                      # debug, info, warn, error

[paths]
sampling_profiles = "/etc/kbi/sampling"
tiers = "/etc/kbi/tiers.yaml"           # read only for the agent-gateway fallback (ADR-0019 d10)
listing_cache = "/var/lib/kbi/kernel/listings"

[routing]
namespace_separator = "__"              # validated: allowed characters, cannot occur in server names
resource_scheme = "kbi"                 # kbi://<server>/<original URI, verbatim>
# Minimum 34 (ADR-0013 d8, ADR-0022 d8).
max_wire_name = 64

[connection]
connect_timeout_secs = 10
idle_timeout_secs = 300                 # per session
reconnect_backoff_initial_ms = 1000
reconnect_backoff_max_ms = 30000
max_sessions_per_server = 4             # approval record may raise per server
max_sessions_per_server_ring2 = 2
serialized_queue_timeout_secs = 60      # one-in-flight queue for servers that cannot correlate

[limits]
max_message_bytes = 16777216            # per message, enforced by readers (ADR-0017 d2)
writer_queue_messages = 1024            # per connection; a full queue closes that connection

[permissions]
policy_cache_ttl_secs = 300             # fallback re-resolution for changes made outside the CLI

[sampling]
fallback_enabled = true                 # use the sampling server when an agent lacks sampling
default_budget_per_agent = 100000       # tokens, per agent identity
default_budget_per_server = 50000       # tokens, per agent and server
```

Compiled-in defaults that are not configuration keys:
- listing fetch caps: 100 pages and 10,000 entries per listing (ADR-0018 d4);
- summary length: 120 characters (ADR-0019 d9);
- downstream instructions cap: 8 KiB (ADR-0019 d9).

### 6.2 apply.toml

Ring floors, templates and encoders are compiled into kbi-apply and are not configurable.

```toml
# /etc/kbi/apply.toml

[paths]
approvals = "/etc/kbi/approvals"
agents = "/etc/kbi/agents"
config = "/etc/kbi/config"
generated = "/etc/kbi/generated"
sampling = "/etc/kbi/sampling"
packages = "/var/lib/kbi/packages"
quarantine = "/var/lib/kbi/quarantine"
state = "/var/lib/kbi/apply"
unit_directory = "/etc/systemd/system"
audit_log = "/var/lib/kbi/audit/apply.log"

[accounts]
# shadow (default) | userdb. Platform install offers userdb only when nss-systemd is
# configured and systemd-userdbd is active (ADR-0022 d5).
backend = "shadow"
home_base = "/home"                     # from useradd's defaults; set at platform install

[packages]
quarantine_expiry_hours = 24
```

---

## 7. Tool Discovery and KBI Instructions

This section implements the purpose in 1.1.

### 7.1 What a client sees

To the agent's client, KBI is a single MCP server, connected through `kbi connect`. On connect, the client receives:

1. **`instructions`** in the kernel's `initialize` result: the **KBI instructions**, assembled for this agent (7.2).
2. **`tools/list`** containing:
   - the Tier 1 tools: core-fs read tools for every agent; `write_file` and `execute_command` only for agents with exec;
   - tools of servers promoted to Tier 1 for this agent;
   - the two meta-tools.
3. **`resources/list`, `resources/templates/list` and `prompts/list`** from the agent's permitted servers, with names and URIs mapped as in 13.3.

Everything else is reached on demand:

| Meta-tool | Argument | Returns |
|---|---|---|
| `list_namespace_tools` | `namespace` (optional) | With a namespace: that namespace's tools with full schemas, original names, and that server's own `instructions`. Without: the agent's current namespaces with summaries, which is the live view when servers have been installed or access has changed since connect. |
| `read_skill` | `namespace` | The server's SKILL.md, with that server's own `instructions` appended. |

Both apply the exec gate and the agent's permissions. Neither ever reveals a server the agent may not use.

### 7.2 Who assembles what

- **Agent-gateway assembles each agent's profile** (ADR-0019 d3 and d4): tier placement and KBI instructions, built deterministically from templates. Its inputs are:
  - the agent's permitted servers, supplied by the kernel from its own group lookup;
  - whether the agent has exec;
  - `/etc/kbi/tiers.yaml`;
  - each server's one-line summary, the `description` in its installed manifest.
- **The kernel delivers and enforces** (ADR-0019 d5):
  - it requests the profile at agent connect, and again when the agent's permissions or the set of installed servers change;
  - it places the instructions in `initialize`;
  - it enforces tier placement and the compiled-in exec gate.

  Changes to tier placement reach the client through `notifications/tools/list_changed`. The instructions of an existing connection stay as sent, because MCP fixes them at `initialize`.
- **When agent-gateway is unavailable,** the kernel reads `tiers.yaml` itself and returns plain instructions listing the permitted namespaces and their summaries (ADR-0019 d10).

### 7.3 Content

KBI instructions contain:
- a short explanation of what KBI is;
- the agent's Tier 2 namespaces with summaries;
- how to use the meta-tools;
- the note that calling `list_namespace_tools` with no namespace returns the current namespaces.

They never contain Tier 1 schemas, which the client already has, or downstream servers' own instructions, which are returned only on demand (ADR-0019 d6 to d8). An example for an agent permitted `postgres` and `github`:

```
KBI connects you to several MCP servers through this one connection.
Some tools are listed directly. Others are grouped into namespaces that you open on demand.

Namespaces available to you. Descriptions are supplied by each server's package:
- postgres: "PostgreSQL query, schema inspection, and LLM-assisted analysis."
- github: "GitHub issues, pull requests, and repository search."

To use a namespace:
- call list_namespace_tools with {"namespace": "<name>"} for its tools and their schemas;
- call read_skill with {"namespace": "<name>"} for its usage guide.
Call list_namespace_tools with no arguments to see your current namespaces.
This list can change during a session.
```

### 7.4 Untrusted text

Summaries and downstream instructions are written by package authors (ADR-0019 d9):
- **Summaries:** single-line plain text, control characters removed, capped at 120 characters, and listed as quoted data in a delimited section. They are shown to root in the install review.
- **Downstream instructions:** capped at 8 KiB and delivered only through the meta-tools.

### 7.5 Terminology

"System prompt" in Revision 2, the README and ADR-0009, 0015 and 0017 means KBI instructions as defined here. It never means the client's own system prompt, a future operator agent's prompt, or downstream servers' instructions passed through (ADR-0019 d2).

---

## 8. Tier Configuration

`/etc/kbi/tiers.yaml` is written by the root CLI (`kbi tier`) and read by agent-gateway. The kernel reads it only for the fallback in 7.2.

It controls **placement** only. The exec gate on core-fs `write_file` and `execute_command` is compiled into the kernel and applies however this file is edited (ADR-0010 d18). It is the only tool-level gate: KBI has no per-tool permissions, and the Revision 2 `tier1_gated` section is removed (ADR-0023). A `tier1_gated` key in an existing file produces a warning and is ignored. In Revision 3, `tier1` is a list of `{server, tools}` entries, which is a breaking change (ADR-0012 d17).

```yaml
# /etc/kbi/tiers.yaml

# Tier 1: listed directly in tools/list.
# core-fs write_file and execute_command are additionally gated by exec (compiled in):
# they are listed and callable only for agents with exec, including in list_namespace_tools.
tier1:
  - server: core-fs
    tools: [read_file, list_directory, search_files, grep, write_file, execute_command]

# Tier 2: everything else, reached through KBI instructions and the meta-tools.
tier2: all_others

# Optional: hide specific tools or prompts (original names) from all agents.
# Hidden items are neither listed nor callable. KBI never hides anything by itself.
hide:
  github: [delete_repository]

# Optional per-agent promotions, keyed by username.
agent_overrides:
  alice:
    tier1_additions: [postgres]
  claude:
    tier1_additions: [postgres, github]
```

---

## 9. Identity, Accounts and Groups

### 9.1 Platform accounts (created at platform install through sysusers.d)

```
kbi-kernel        user: runs the kernel. Group kbi-kernel reads sampling profiles.
kbi-system        group: owns every server socket; the kernel's primary group
kbi-agents        group: may connect to kernel.sock; every agent account is a member
kbi-exec          group: grants core-fs write_file and execute_command
kbi-apply-units   group: may submit requests on the apply-units socket (the policy server)
kbi-policy, kbi-registry, kbi-sampling, kbi-agent-gw
                  users: the system servers (ADR-0020 d3)
```

### 9.2 Per-server groups

`kbi-server-<name>` is created by kbi-apply when a server is installed and removed when it is uninstalled. The GID is allocated by the system. The group is a permission marker: membership lets an agent use that server. No socket or file is owned by a `kbi-server-*` group.

### 9.3 Agents

**What an agent is.** An agent is any Linux account that root makes an agent (ADR-0011 d6 to d10). There is no `agent-` prefix and no KBI name grammar: a username only has to be acceptable to the system and to systemd's `User=`.

```
$ kbi agent add claude --servers=postgres,github
    claude does not exist: created as useradd would (system-allocated UID, default shell and
    home); added to kbi-agents, kbi-server-postgres, kbi-server-github;
    record /etc/kbi/agents/claude.toml (created_by_kbi = true, network = none);
    kbi-core-fs@claude.socket enabled (instance starts on demand)

$ kbi agent add alice --servers=postgres
    alice exists: adopted. Added to kbi-agents and kbi-server-postgres;
    record created (created_by_kbi = false, network = full).

$ kbi agent grant-exec claude
$ kbi agent allow-path claude /srv/projects/webapp --rw
$ kbi agent network claude proxied --host github.com:443 --host crates.io:443
```

**Adding and removing:**
- **Adding:** when KBI creates an account whose home directory already exists, it warns, copies no skeleton files and leaves ownership unchanged, as `useradd` does.
- **Removing a created account:** `kbi agent remove` deletes it as `userdel` does, keeping the home directory unless `--purge` is given.
- **Removing an adopted account:** only KBI's memberships, core-fs instance and record are removed. The account stays.

**Agent records:**
- **Who writes them:** only the root CLI, at `/etc/kbi/agents/<user>.toml` (10.2).
- **Applying:** the CLI asks kbi-apply to apply a record. kbi-apply also applies all records at boot.
- **What applying does:** it creates what is missing, adds the listed memberships, and removes memberships that the previous version of the same record listed.
- **Changes made outside KBI:** kbi-apply never reverts root's changes made by other means (`usermod`, editing userdb files). `kbi doctor` lists differences for information only.
- **Groups that bypass the kernel:** a record may list any extra groups. When one of them bypasses the kernel (`kbi-system`, `kbi-apply-units`), the CLI warns but does not refuse.

**Storage** (ADR-0022 d4 to d6):
- **shadow-utils, the default:** accounts, groups and memberships are ordinary `/etc/passwd`, `/etc/group` and `/etc/shadow` entries. Root can manage them with `usermod`, `gpasswd` and the other standard tools.
- **userdb, an option chosen at platform install:** accounts are systemd JSON records in `/etc/userdb/`. It is offered only when nss-systemd is configured for `passwd` and `group` and `systemd-userdbd` is active. Without userdbd, drop-in records do not resolve; stock Debian 13 is an example. Shadow-utils tools do not see userdb accounts.

The installer reports which back end it chose and why.

### 9.4 Connecting clients

Clients configure KBI as one ordinary stdio MCP server:

```json
{ "mcpServers": { "kbi": { "command": "kbi", "args": ["connect"] } } }
```

`kbi connect` copies newline-delimited JSON-RPC between its standard input and output and `/run/kbi/kernel.sock`, in both directions, without interpreting messages. It exits when either side closes (ADR-0014 d1 to d3). The bridge runs as the client's account, so SO_PEERCRED identifies the agent.

KBI does not launch agents. Any ordinary method that runs the client under the agent's account works:
- the user's own login session, for an adopted account;
- `run0 -u <user>` or `sudo -u <user>`;
- `machinectl shell <user>@`;
- a systemd user service with lingering enabled;
- a system unit with `User=<user>`.

`docs/agent-integration.md` includes an example unit for headless agents. It is not a platform unit.

**Several connections per account** (ADR-0014 d6 to d9):
- **What they share:** all connections from one account, such as an agent and its sub-agents, are one agent. They share its sessions to servers, its permissions, its core-fs instance and its budgets.
- **Where relays go:** a relayed sampling or elicitation request goes to the connection that sent the originating request.
- **Capabilities:** a session advertises a capability to a server if any of the agent's live connections declared it.

### 9.5 How the kernel resolves permissions

When a client connects, the kernel:
1. takes the peer UID from SO_PEERCRED;
2. reads the account's groups itself through NSS, outside the router task (ADR-0009 d9, ADR-0017 d4).

Groups decide access however they were set:
- `kbi-server-<name>` for each server;
- `kbi-exec` for the gated tools.

Agent-gateway supplies tier placement and instructions, but never group membership.

The kernel serves any peer that can connect to `kernel.sock`, meaning members of `kbi-agents` and root. There is no UID range check (ADR-0009 d10).
- **Root agents (uid 0)** have access to every server and every gated tool. Their core-fs runs as root without a sandbox (3.5).
- **Same-UID access:** a peer whose UID equals the kernel's own has access to every server (ADR-0018 d16). This is intended behaviour. On an installed system the kernel runs as `kbi-kernel`, which only root can become. In a development setup the kernel runs as the developer's own account. In both cases the beneficiary already controls the kernel. These connections are audited like any other.

### 9.6 Revocation

After kbi-apply applies an account change, it notifies the kernel on `/run/kbi/kernel-control.sock`. The kernel re-resolves that agent at once (ADR-0009 d12):
- **Lost servers:** sessions to them are closed, and their in-flight requests fail.
- **Listings:** `list_changed` notifications are sent to the agent.
- **Revoked exec:** the kernel cancels the agent's in-flight `write_file` and `execute_command` calls, and the agent gets a permission error. Core-fs is sent `notifications/cancelled` and terminates the cancelled command's processes (Phase 5).
- **Removed agent:** all its connections are closed.

Changes root makes outside the CLI take effect at the next connection, on `kbi agent refresh <user>`, or after `policy_cache_ttl_secs`.

### 9.7 Example

```
              kbi-agents  kbi-exec  kbi-server-postgres  kbi-server-github   network
alice (adopted)    ✓          ✓             ✓                   -             full
claude (created)   ✓          ✓             ✓                   ✓             proxied
helper (created)   ✓          -             -                   -             none
root               (full access as root agent; core-fs unsandboxed)
kbi-kernel         primary group kbi-system: reaches every server socket
```

### 9.8 Server accounts

Servers are Linux accounts too (ADR-0020):
- **Shared installed servers** run as `kbi-mcp-<name>`:
  - a system account with a system-range UID, its state directory as home, and `nologin`;
  - created by kbi-apply at install, through the same back end as agents (shadow-utils by default);
  - never a member of `kbi-agents`, so it can never connect to the kernel as an agent;
  - root may grant it access with ordinary tools (groups, ACLs, file ownership, database roles), and KBI never reverts this;
  - removed at uninstall, with its state kept unless `--purge` is given; a reinstall reassigns kept state to the new account.
- **System servers** run as `kbi-policy`, `kbi-registry`, `kbi-sampling` and `kbi-agent-gw`, created by sysusers.d.
- **Per-agent servers and core-fs** run as the agent.
- **Egress proxies** keep `DynamicUser=yes`. They are stateless and never need access granted.

---

## 10. Records, File Ownership and Server Lifecycle

### 10.1 Approval record

Written by the root CLI at install and update. It records what root granted (ADR-0002 d6, ADR-0007 d23, ADR-0008, ADR-0010 d6, ADR-0016 d5). kbi-apply rejects any request that exceeds it.

```yaml
# /etc/kbi/approvals/postgres.yaml   (0600 root, written only by the kbi CLI)
server: postgres
approved_at: 2026-11-05T14:02:11Z
package:
  version: 2.1.0
  digest: sha256:9c1e…                  # binds the approval to this exact archive
ring: 1                                 # 0 only if root deliberately grants it
transport: socket
network:
  mode: direct
  destinations: ["127.0.0.1/32", "::1/128"]
  ports: [5432]
  resolver: none
  hosts: []                             # proxied; a private destination carries a range:
                                        #   { host: nas.local, port: 8443, range: 192.168.1.20/32 }
  auth_hosts: []                        # filled by kbi server auth for remote servers
paths:
  read_only: []
  read_write: []
capabilities: []
limits: { memory: 1G, tasks: 64, cpu_quota: 50% }
sampling:
  enabled: true
  tools: { analyze: { max_tokens: 2000, max_rounds: 3 }, explain: { max_tokens: 2000, max_rounds: 3 } }
elicitation:
  enabled: false
  tools: {}
instancing: shared                      # shared | per-agent (ADR-0020 d12)
home_access: none                       # per-agent only
max_sessions: 4
forward_roots: false
summary: "PostgreSQL query, schema inspection, and LLM-assisted analysis."   # from the review
skill_uri: skill://postgres/SKILL.md    # both filled by the CLI from the registry (ADR-0027 d2)
```

### 10.2 Agent record

```toml
# /etc/kbi/agents/claude.toml   (0600 root, written only by the kbi CLI)
user = "claude"
created_by_kbi = true                   # removal deletes the account (ADR-0011 d9)
servers = ["postgres", "github"]
exec = true
extra_groups = []                       # any groups root chooses; CLI warns about kernel bypass

[network]
mode = "proxied"                        # none | proxied | full
hosts = ["github.com:443", "crates.io:443"]

[paths]
read_write = ["/srv/projects/webapp"]
read_only = ["/srv/reference"]

[limits]
memory = "4G"
tasks = 512

# Optional overrides
# home = "/home/claude"
# shell = "/bin/bash"
```

### 10.3 File ownership

Each security-relevant file has exactly one writer (ADR-0010 d1 and d2):
- **the root CLI** writes admin-authored inputs;
- **kbi-apply** writes derived outputs, from typed requests, with recorded hashes;
- **MCP servers** write only inside their own StateDirectory.

No directory has two writers. The table is kept machine-readable in `spec/file-ownership.json`. `kbi doctor` reports owner, mode and hash for every row, for information only.

| File | Writer | Source of truth | Check | Readers |
|---|---|---|---|---|
| `/etc/kbi/approvals/<server>.yaml` (0600 root) | CLI | root | none | kbi-apply |
| `/etc/kbi/agents/<user>.toml` (0600 root) | CLI | root | none | kbi-apply |
| `/etc/kbi/config/<server>/config` (0600 root; always present, empty when the package declares no keys) | CLI | root; keys from the manifest | key grammar; required keys | server via LoadCredential |
| `/etc/kbi/credentials/<server>/*` (0600 root) | CLI (`kbi server auth`) | consent flow | none | server or shim via LoadCredential |
| `/etc/kbi/tiers.yaml` (0644 root) | CLI (`kbi tier`) | root | placement only | agent-gateway; kernel for fallback |
| `/var/lib/kbi/packages/<server>/<hex>/`, named by the digest's hex part | kbi-apply | archive | digest equals approval digest; tar rules | server (read-only) |
| `/etc/systemd/system/kbi-mcp-<server>.*` and kbi-apply drop-ins | kbi-apply | typed unit request | ring floor and approval | systemd |
| `/etc/systemd/system/kbi-core-fs@<user>.service.d/50-kbi-agent.conf`, `kbi-core-fs@root.service` | kbi-apply | agent record | core-fs floor and agent record | systemd |
| `/etc/kbi/generated/servers/<server>/shim.toml` (0600 root) | kbi-apply | unit request (transport) | remote host in approved hosts | shim via LoadCredential |
| `/etc/kbi/generated/servers/<server>/egress.toml` (0600 root) | kbi-apply | request hosts, within approval `hosts` and `auth_hosts` | ring floor and approval | `kbi-egress@<server>` via LoadCredential |
| `/etc/kbi/generated/agents/<user>/egress.toml` (0600 root) | kbi-apply | agent record | none | `kbi-agent-egress@<user>` via LoadCredential |
| `/etc/kbi/sampling/<server>.json` (0640 root:kbi-kernel) | kbi-apply | profile request from policy | within approval scope; Ring 2 off unless approved | kernel |
| `kbi-server-<server>` group | kbi-apply | install and uninstall | name grammar | kernel |
| Agent accounts and memberships | kbi-apply | agent records | none | NSS |
| `kbi-mcp-<server>` service accounts | kbi-apply | install and uninstall | name grammar | systemd, NSS |
| `/etc/systemd/system/kbi-mcp-<server>@.{service,socket}` and per-instance drop-ins | kbi-apply | typed per-agent request, agent records | ring floor and approval | systemd |
| `/etc/systemd/system/kbi-sampling.service.d/50-kbi-network.conf` | kbi-apply | sampling approval record | approval | systemd |
| `/var/lib/kbi/per-agent/<server>/<user>/` | the instance | the instance | none | the instance |
| `/var/lib/kbi/apply/` (0700 root) | kbi-apply | accepted requests and hashes | none | kbi-apply |
| `/var/lib/kbi/quarantine/<hex>/` (0755 root) | kbi-apply | staged archive | tar rules | registry, by path |
| `/var/lib/kbi/audit/apply.log` | kbi-apply | its own decisions | append-only | root |
| Rotated tokens in a server's StateDirectory | shim | seed credential and refresh | seed hash | shim |
| `/var/lib/kbi/kernel/listings/` | kernel | live listings | none | kernel |
| `/etc/kbi/generated/catalog.json` (0640 root:kbi-kernel) | kbi-apply | approval records | entries checked by kbi-apply and again by the kernel | kernel (ADR-0027) |

There is no `/etc/kbi/servers/`. Secrets are 0600 root inside 0700 directories and reach a server only through LoadCredential, which PID 1 reads as root. The kernel cannot read them (ADR-0010 d4).

### 10.4 Package format and handling

A package is an **uncompressed POSIX tar archive** (ustar or pax) with `kbi-manifest.yaml` and the `SKILL.md` resource at its root. The CLI accepts compressed archives and decompresses them before handing them over. kbi-apply never decompresses and parses no package-supplied YAML; it reads root-authored records only (ADR-0010 d7, ADR-0027 d1).

1. **Handover.** The CLI passes the archive to kbi-apply as an open file descriptor (SCM_RIGHTS) with the `stage-package` request, never as a path. The descriptor must be a regular file or a pipe. kbi-apply reads the admin socket with `recvmsg`, so a descriptor is never silently dropped, and rejects one sent with any other request. It computes the archive's SHA-256 digest while reading, and gives up after 30 seconds without data (ADR-0043 d8, d9).
2. **Format.** Headers must carry the POSIX magic. GNU-format archives, which plain `tar -cf` writes on GNU systems, are rejected with an error naming `tar --format=pax`. Pax headers may hold `path`, `linkpath` and `size`, which are used, and `mtime`, `atime`, `ctime`, `uid`, `gid`, `uname` and `gname`, which are ignored; any other key rejects the archive. A pax global header is accepted only when it holds `comment` alone, as `git archive` writes. Only zero bytes may follow the end-of-archive marker (ADR-0043 d1 to d3, d7).
3. **Strict unpacking** into `/var/lib/kbi/quarantine/<hex>/`, named by the digest's hex part:
   - **Accepted:** regular files, directories, and relative symlinks that stay inside the tree, with any `..` components at the start of the target only, so that no combination of links can climb out (ADR-0044 d1). `.` path components are dropped, so `./a.txt` is `a.txt`.
   - **Rejected:** absolute or escaping symlinks, hardlinks, devices, FIFOs, sockets, paths with `..`, absolute paths, non-UTF-8 paths and control characters, and a repeated path other than an existing directory. Any one rejected entry rejects the whole archive.
   - **Normalized:** setuid, setgid and sticky bits are stripped. Files become 0644, or 0755 if any execute bit was set. Directories become 0755, and missing parents are created. Everything is owned by root:root. Timestamps are not kept.
   - **Limits:** 1 GiB total, 100,000 entries, 255-byte paths and depth 32 after normalization, and a 2 GiB stream (ADR-0044 d3, d4).
   - **File creation:** every file is created with `openat` relative to a directory descriptor, with `O_NOFOLLOW`, `O_EXCL` and `O_CREAT`.
   - **Staging:** the archive is unpacked into a private `.staging-*` directory (0700) and renamed to its entry only when complete, so the registry never sees a partial package (ADR-0043 d4 to d6, d10).
   - **Modes:** quarantine directories are 0755, so the registry reads staged packages directly. A staged package is readable by local users, by design (ADR-0021 d1 to d3).
4. **Expiry.** Entries not installed within 24 hours, by their directory's modification time, are removed at the start of every `stage-package` request, and at boot from Phase 4b. Staging a digest already in quarantine returns the existing entry and resets its age (ADR-0043 d11).
5. **Install** is an atomic rename to `/var/lib/kbi/packages/<server>/<hex>/`, named by the digest's hex part without `sha256:`, because a `:` would be read as a separator in systemd's bind directives (ADR-0029 d2). It is done only when the approval record names that digest. Installing an installed digest is accepted; a digest not in quarantine must be staged again. The packages directory is its own record: removal deletes only `packages/<server>/<hex>/`, without following links or crossing mounts (ADR-0043 d12, d13).
6. **Units** reference the digest directory directly; there is no `current` link. An update installs the new digest alongside the old one, re-renders, restarts, and then removes the old directory. A failed update leaves the old version running.

### 10.5 Install

`kbi install <archive> [--trust=ring1]` (ADR-0010 d14, ADR-0015 d3):

1. **CLI → kbi-apply** (admin socket): stage the archive. Returns the digest.
2. **CLI → registry** (direct socket): validate the manifest in quarantine. Returns the requested privileges, the config keys, the namespace summary, and any tool names that will be mapped.
3. **Root reviews and approves.** The CLI shows:
   - ring, transport and network, flagging plain-http endpoints as unencrypted;
   - for private destinations: the resolved address and the proposed range, which root may widen (ADR-0021 d9);
   - identity: shared (its own account), or per-agent with its `home_access`, noting that root agents also receive an instance (ADR-0020 d12);
   - paths and capabilities;
   - sampling and elicitation scope, with purposes;
   - the summary text that will appear in KBI instructions;
   - mapped tool names.

   It then writes the approval record (including the digest) and the config file, which is empty when the package declares no keys, since every unit loads it.
4. **CLI → kbi-apply:** install package `<server>` at `<digest>`.
5. **CLI → policy** (direct socket): build requests for `<server>`. The CLI passes the approved values, because policy cannot read approval records. Policy submits the typed unit request and the profile request on the units socket. kbi-apply then:
   - checks both against the ring floor and the approval;
   - creates the server account `kbi-mcp-<server>` for a shared server; for a per-agent server, renders the templates and enables instances for agents whose records list it (ADR-0020 d9, d13, d14);
   - renders and verifies;
   - writes the units, generated shim and egress files, and profile;
   - creates `kbi-server-<server>`;
   - enables the socket.
6. **kbi-apply → kernel** (control socket): server added. The kernel loads the profile, then opens one control session to fill the listing cache (12.3). Failure, for example a remote server not yet authorized, is logged, and the cache fills on first use.
7. For remote OAuth servers, root runs `kbi server auth <server>` (10.8).

### 10.6 Update

`kbi update <server> <archive>` follows the install steps. Every new digest needs approval (ADR-0010 d15):
- the CLI shows the difference in requested privileges against the current approval;
- if nothing widens, one confirmation is enough;
- otherwise root approves each widened item.

### 10.7 Uninstall

`kbi uninstall <server>` (ADR-0010 d16, ADR-0009 d13):

1. The CLI removes the server from every agent record, and kbi-apply applies those records.
2. kbi-apply stops and disables the units (every instance, for a per-agent server). It then removes the units, generated files, profile, `kbi-server-<server>` group, package directories and the server account. The server's state directory is kept unless `kbi uninstall --purge` is given (ADR-0020 d10).
3. The CLI moves the approval and config to `/etc/kbi/archive/<server>/<timestamp>/` (0700 root).
4. kbi-apply notifies the kernel. The CLI tells the registry to forget the server.

Installing a server again under the same name later is an ordinary new install with a fresh approval, because the archived approval is not reused. If the state directory was kept, kbi-apply assigns it to the new account and reports this (ADR-0020 d11).

### 10.8 Changes after install

- **Sampling and elicitation** (`kbi sampling enable`, scope changes): the CLI edits the approval record, and policy resubmits the profile request. kbi-apply checks it, writes it and notifies the kernel, which reloads. If notification fails, the kernel keeps the previous profile and `kbi doctor` reports the mismatch (ADR-0010 d17).
- **Authorization** (`kbi server auth <server>`), run by root outside any sandbox:
  1. performs MCP authorization discovery (protected-resource metadata, then authorization-server metadata);
  2. runs consent in the user's browser through a local redirect listener;
  3. writes the seed credential;
  4. records `auth_hosts` in the approval and shows them;
  5. has kbi-apply re-render the egress allow-list (ADR-0016 d5 and d6).
- **Policy refresh** (`kbi policy refresh <server>`): policy resubmits the requests and kbi-apply re-renders.
- **Sampling provider** (`kbi sampling configure <provider> [--endpoint <url>]`): writes the sampling approval record and credential, and kbi-apply renders the sampling server's network (3.3, ADR-0021 d4 to d8).
- **Agent grants for per-agent servers:** adding a per-agent server to an agent record enables that agent's instance, and removing it disables the instance (ADR-0020 d14).

### 10.9 Root's edits and drop-ins

- **kbi-apply never touches drop-ins it did not write,** in any location (unit-specific, name-prefix such as `kbi-mcp-.service.d/`, or type-wide). Servers affected by them run normally.
- **Root-edited generated files** are saved beside themselves and regenerated.
- **Visibility:** `kbi server show <server> --effective` displays the merged effective properties and every applicable drop-in, and marks differences from what kbi-apply rendered, for information only (ADR-0008 d14, d18 and d19).

---

## 11. Filesystem Layout (Runtime)

```
/usr/lib/kbi/
├── kbi-kernel
├── kbi-apply
├── kbi-shim
├── kbi-egress
└── servers/
    ├── kbi-policy
    ├── kbi-registry
    ├── kbi-sampling
    ├── kbi-agent-gw
    └── kbi-core-fs

/usr/bin/kbi                            # CLI, including kbi connect

/etc/kbi/                               # 0755 root
├── kernel.toml
├── apply.toml
├── tiers.yaml                          # 0644; written by kbi tier
├── approvals/                          # 0700; approval records (CLI)
├── agents/                             # 0700; agent records (CLI)
├── config/<server>/config              # 0700 dirs, 0600 files; server config values (CLI)
├── credentials/<server>/               # 0700; OAuth and bearer seed credentials (CLI)
├── generated/                          # 0700; written by kbi-apply
│   ├── servers/<server>/shim.toml
│   ├── servers/<server>/egress.toml
│   └── agents/<user>/egress.toml
├── sampling/<server>.json              # 0640 root:kbi-kernel; written by kbi-apply
├── archive/<server>/<timestamp>/       # 0700; approvals and config of uninstalled servers
└── ring-defaults/ring{0,1,2}.yaml      # non-floor defaults read by policy

/etc/passwd, /etc/group, /etc/shadow    # agent and server accounts, kbi-server-* groups
                                        #   (shadow-utils back end, the default)
/etc/userdb/                            # the same, when root chose the userdb back end

/etc/systemd/system/                    # written by kbi-apply (root may add drop-ins)
├── kbi-mcp-<server>.{service,socket}
├── kbi-core-fs@<user>.service.d/50-kbi-agent.conf
├── kbi-core-fs@root.service            # only if root is an agent
├── kbi-mcp-<server>@.{service,socket}   # per-agent servers; per-instance drop-ins in @<user>.service.d/
└── kbi-sampling.service.d/50-kbi-network.conf   # sampling network (ADR-0021)

/usr/lib/tmpfiles.d/kbi.conf
/usr/lib/sysusers.d/kbi.conf

/var/lib/kbi/                           # 0755 root
├── packages/<server>/<hex>/            # root-owned, read-only to servers; named by the digest's hex part
├── quarantine/<hex>/                   # 0755; staged archives (expire after 24 h)
├── apply/                              # 0700; accepted requests and output hashes
├── audit/apply.log                     # kbi-apply audit trail
├── kernel/listings/<server>.json       # kernel listing cache (StateDirectory=kbi/kernel)
├── servers/<server>/                   # shared servers' state, 0700 kbi-mcp-<server> (rotated tokens)
├── sandbox/<server>/                   # Ring 2 shared servers' state, 0700 kbi-mcp-<server>
├── per-agent/<server>/<user>/          # per-agent servers' state, owned by the agent
├── policy/                             # policy server state
├── registry/                           # manifest snapshots, catalog
└── sampling/usage.db                   # token ledger

/home/<user>/                           # agent home directories, as useradd assigns them

/run/kbi/                               # runtime (tmpfs)
├── kernel.sock                         # 0660 root:kbi-agents
├── kernel-control.sock                 # 0600 kbi-kernel; uid 0 peers only
├── apply-units.sock                    # 0660 root:kbi-apply-units
├── apply-admin.sock                    # 0600 root
├── system/{policy,registry,sampling,agent-gw}.sock     # 0660 root:kbi-system
├── servers/<server>.sock                                # 0660 root:kbi-system
├── agents/<user>/core-fs.sock                           # 0660 root:kbi-system
├── agents/<user>/<server>.sock                          # per-agent installed servers
└── egress/                             # 0700 root
    ├── servers/<server>.sock           # 0666, reachable only through the bind mount
    └── agents/<user>.sock

/run/kbi-mcp-<server>/egress.sock       # bind-mounted view inside a proxied server's unit
/run/kbi-core-fs-<user>/egress.sock     # bind-mounted view inside a proxied agent's core-fs
```

Only the egress proxies use `DynamicUser=yes`, and they keep no state. Every other path above is a real location, owned as shown (ADR-0020 d7).

---

## 12. Boot and Connection Lifecycle

### 12.1 Boot

```
1. systemctl start kbi.target
2. tmpfiles creates /run/kbi and its subdirectories.
   systemd creates every socket: kernel, kernel-control, apply-units, apply-admin, system
   servers, installed servers, per-agent core-fs, egress. Nothing else is running yet.
3. kbi-apply-boot.service applies agent records (ADR-0009 d7).
4. kbi-kernel.service starts. System-server sockets are wanted, never required.
5. The kernel loads kernel.toml, sampling profiles and listing caches, and seeds the routing
   table. Every session is disconnected, and no server process has been started.
6. The kernel reports READY=1 once its own sockets are open and its state is loaded.
7. The router processes its inbox (section 13).
```

No system server is needed for boot or routing (ADR-0017 d7). Every server, system servers included, starts when the kernel first connects to it.

### 12.2 Sessions

The kernel opens one MCP session per (agent, server), each with its own `initialize` (ADR-0007 d1). Each session has a state: disconnected, connecting, ready or draining. The server process's state follows from its sessions.

- **Connect.** The first request that needs a session moves it to connecting. The kernel:
  1. connects to the socket, which makes systemd start the unit if it isn't running;
  2. advertises the agent's capabilities (13.2);
  3. records the server's negotiated revision, or closes the session if it is unsupported (ADR-0018 d14);
  4. refreshes listings if they are stale.

  The triggering request waits until the session is ready or the connect timeout expires.
- **Cap.** Each server allows at most `max_sessions_per_server` sessions (Ring 2: `max_sessions_per_server_ring2`; the approval may raise it). When the cap is reached, the least recently used idle session is closed. If there is none, the request waits until a slot frees or the connect timeout expires. Per-agent servers have one instance per agent and no cap.
- **Idle release.** A session with no in-flight requests, no tasks and no subscriptions for `idle_timeout_secs` is closed. A server or shim exits when its last connection closes, and systemd reactivates it on the next connection.
- **Loss.** On end-of-file or error, only that session's in-flight requests and relays fail, with a JSON-RPC error to their originating connection. Reconnection with backoff happens only when the agent next needs the server.
- **Listings.** Listings are server-wide. A `list_changed` notification on any session triggers one refresh, with every page fetched within the caps, and fan-out to permitted agents.

### 12.3 Control sessions

A control session (ADR-0007 d8, ADR-0015 d9, ADR-0017 d8) is a kernel-only session to any server:
- it advertises no client capabilities, so it can never carry sampling, elicitation or roots;
- it is used only for listings and health;
- it is opened when needed and idle-released;
- it does not count toward the cap.

It fills the listing cache after install, and refreshes listings for servers that have no agent session.

### 12.4 Listing cache

The kernel stores each server's latest live listings, all pages, in `/var/lib/kbi/kernel/listings/<server>.json` (ADR-0015 d2 to d5).

While a server is disconnected, the cache serves:
- the summaries in KBI instructions;
- Tier 1 and promoted tool listings;
- `list_namespace_tools`.

If a server has no cache:
- `list_namespace_tools` for it connects lazily;
- Tier 1 and promoted servers are connected when an agent connects;
- the summary comes from the manifest description.

### 12.5 Failures and degraded operation

- **Failure reporting.** When a connection to a server fails, the kernel reads the socket and service state from systemd over D-Bus (read-only, unprivileged). It returns an error naming the cause, for example: `server postgres failed: start limit reached; run "kbi server reset postgres"`. `kbi status` shows the same. `kbi server reset <server>` runs `systemctl reset-failed` on both units and starts the socket again, with `--agent <user>` for a per-agent server such as core-fs (ADR-0017 d10 and d11). A server that hits its start limit leaves its socket failed and not listening, so clearing the failure alone would not make it reachable.
- **Degraded operation** (ADR-0017 d9):
  - **agent-gateway down:** default tiers from `tiers.yaml` and plain KBI instructions;
  - **sampling down:** fallback sampling and the ledger are unavailable, so requests that need them fail;
  - **policy or registry down:** install-time CLI operations fail with a clear error, and routing is unaffected.

  Each case is shown in `kbi status`, and the kernel retries on the next need.

---

## 13. Kernel Runtime and Message Pipeline

### 13.1 Runtime model

```
   agent connections        server sessions          control socket
   (kbi connect)            (agent and control)      (kbi-apply)
        │  ▲                     │  ▲                     │
   reader  writer           reader  writer             reader
   task    task             task    task               task
        │  ▲                     │  ▲                     │
        ▼  │ bounded queues      ▼  │                     ▼
   ┌──────────────────────────────────────────────────────────────┐
   │                    ROUTER TASK (single owner)                │
   │  routing table · listing cache · sessions · ID maps ·        │
   │  permissions · tiers · profiles · budgets · subscriptions    │
   │  one input at a time · never performs I/O                    │
   └──────────────────────────────────────────────────────────────┘
        │                         ▲                      │
        ▼                         │                      ▼
   blocking-work tasks       timers (idle,           audit queue → journald
   (NSS lookups, file        timeouts, cache         (the only place the
   reads, D-Bus queries)     fallback)               router may wait)
```

(ADR-0017 d1 to d6.)

- **Readers:**
  - enforce `max_message_bytes`;
  - parse JSON-RPC;
  - send `(connection, message)` to the inbox;
  - answer a malformed or oversized message with an error (a null ID where no ID is known), drop it, and keep the connection open.
- **The router** never performs I/O. A full writer queue closes only that connection, fails its in-flight requests and is audited.
- **Blocking work and timers** run outside the router and return their results as messages.
- **Audit.** Every security decision is audited, in order: allowed and denied routing, relays and refusals, permission changes, connection closures.
- **Testing.** The router's logic is a function from (message, state) to (outputs, audit records), tested deterministically.

### 13.2 Pipeline

```
AGENT → KERNEL: REQUEST
  initialize              → capabilities: only what the kernel implements (ADR-0018 d1);
                            instructions: KBI instructions from the agent's profile (7.2);
                            protocolVersion: 2025-11-25 (ADR-0018 d15)
  tools/list, resources/list, resources/templates/list, prompts/list
                          → aggregated for this agent from live listings or cache; tiers,
                            exec gate and hide lists applied; names and URIs mapped (13.3);
                            a single page, no cursor (ADR-0018 d5)
  list_namespace_tools, read_skill
                          → answered by the kernel (7.1); read_skill connects lazily and
                            appends the server's own instructions
  tools/call, prompts/get → 1. resolve the wire name in the routing table
                            2. permission: kbi-server-<name>; exec gate for gated tools
                            3. session for (agent, server): connect, or wait for a slot
                            4. if the server cannot correlate and has sampling or elicitation
                               enabled (always the case at Ring 2): one in flight per
                               session, queue the rest (ADR-0007 d13, d14)
                            5. rewrite the ID and record the session, agent, connection and
                               method; map the progress token
                            6. forward with the original name
  resources/read, subscribe, unsubscribe
                          → reverse kbi://<server>/…; forward on the agent's session;
                            subscriptions counted per session
  completion/complete     → reverse ref/resource and ref/prompt

SERVER → KERNEL: RESPONSE
  1. look up the ID mapping on this session; drop unmatched responses (null-ID errors are
     logged and audited, ADR-0018 d6)
  2. restore the agent's ID; rewrite URIs in result content (resource_link, embedded
     resources), never in structuredContent or tool arguments (ADR-0013 d15 to d19)
  3. forward to the originating connection; cancel any relays attributed to this request

SERVER → KERNEL: REQUEST (sampling/createMessage, elicitation/create, roots/list)
  1. attribute to a pending request on THIS session (ADR-0007 d11):
       a. related-task metadata (inactive until tasks exist)
       b. _meta["dev.kbi/relatedRequestId"] naming a pending tools/call, prompts/get or
          resources/read on this session (ignored at Ring 2)
       c. exactly one such request in flight
     otherwise: error to the server, audit entry
  2. sampling: allow-list for the originating tool, rounds, budget (agent identity and server),
     max_concurrent, tool_use policy (looked up in the routing table), content policy;
     rewrite URIs in embedded resources
     elicitation: allow-list, ring default
     roots/list: forward only if roots were advertised, otherwise an empty list
  3. relay to the connection that sent the originating request (ADR-0014 d7); if that
     connection lacks the capability: fallback sampling if allowed, otherwise an error

AGENT → KERNEL: RESPONSE (to a relayed request)
  accept only if it matches a mapping sent to this connection with this method; otherwise
  drop and audit, removing nothing (ADR-0007 d16)

SERVER → KERNEL: NOTIFICATION (accepted only for state owned by this session, ADR-0007 d17)
  progress                → tokens of requests pending on this session
  cancelled               → request IDs on this session
  resources/updated       → URIs this session's agent subscribed to; rewrite and forward
  message (logging)       → that session's agent; journald
  */list_changed          → refresh listings (all pages); fan out to permitted agents;
                            report tools that appeared since install, for information only

AGENT → KERNEL: NOTIFICATION
  cancelled               → forward to the server; cancel relays attributed to the request
  roots/list_changed      → forward only to this agent's sessions

CONTROL (kbi-apply → kernel)
  agent changed or removed → re-resolve groups; close lost sessions; list_changed; exec
                             revocation; disconnect a removed agent (9.6)
  server added, changed or removed → reload the profile; refresh the agent profile;
                                     fill the listing cache

SESSION LOSS
  fail that session's in-flight requests and relays to their connections; release its
  subscriptions; reconnect on next need (12.2)
```

### 13.3 Names and URIs

- **Tools and prompts** (ADR-0013 d1 to d11, ADR-0018 d12):
  - A name that is valid and fits passes through: `<server>__<name>`.
  - Any other name is mapped: invalid characters become `_`, then `_<first 6 hex of SHA-256 of the original>` is appended, and the readable part is truncated so the whole fits `max_wire_name`. For example, `admin.tools.list` becomes `myserver__admin_tools_list_<h>`.
  - The mapping depends only on the server and the original name.
  - A collision gets a 12-character hash and is reported.
  - The original name is in `_meta["dev.kbi/originalName"]` and in `list_namespace_tools`.
  - If one server lists the same name twice, the first entry wins and the duplicate is reported.
  - The routing table is authoritative. Splitting on the first `__` is only a fallback.
- **Resources:** `kbi://<server>/<original URI verbatim>`. For example, `file:///home/u/notes.md` becomes `kbi://notes/file:///home/u/notes.md`, and the template `file:///{path}` stays a valid template. Reversal is textual: the server name runs up to the first `/`.
  - **Outbound** rewriting covers: resource lists and template lists, read results, `resources/updated`, `resource_link` and embedded resources in tool results, prompt results and relayed sampling, and completion references.
  - **Inbound** reversal covers: read, subscribe, unsubscribe and completion references.
  - Rewritten links carry `_meta["dev.kbi/originalUri"]`, which agents pass to tools.
- **Display:** logs, audit and CLI output show `server/tool`.

### 13.4 Protocol conformance

- **Capabilities:** the kernel advertises only implemented capabilities, with a test per capability (ADR-0018 d1).
- **Listings:** fetched from servers across every page, within the caps. Reaching a cap is reported (ADR-0018 d4).
- **Null-ID responses** are handled without dropping the connection (ADR-0018 d6).
- **Protocol revision:** one supported revision, `2025-11-25`. On server sessions, the negotiated revision is recorded, used for the HTTP header, and an unsupported one closes the session with a reason (ADR-0018 d14 and d15).
- **Extension keys** under `dev.kbi/`: `relatedRequestId`, `originalName` and `originalUri`. They are documented in `docs/protocol-extensions.md`.

---

## 14. CLI Reference

Commands that change the platform run as root. They write admin inputs and ask kbi-apply to apply them. None go through `kernel.sock` (ADR-0009 d11).

```
kbi — Kernel Bound Intelligence Platform Administration

CONNECT
  kbi connect                           stdio bridge to the kernel for MCP clients

PLATFORM
  kbi status                            health: servers, sessions, agents, degraded system servers
  kbi doctor                            ownership table, foreign drop-ins, record differences,
                                        unknown config keys, profile mismatches (informational)
  kbi logs [server|agent] [-f]          journald for KBI units
  kbi audit [--server=] [--agent=]      kernel audit stream and kbi-apply audit log

SERVERS
  kbi install <archive> [--trust=ringN] stage, review, approve, install
  kbi update <server> <archive>         re-approve the new digest; diff of requested privileges
  kbi uninstall <server> [--purge]      --purge also removes the server's state
  kbi server list                       servers with ring, transport, sessions, state
  kbi server status <server>            systemd state and MCP state
  kbi server show <server> [--effective]  rendered unit; --effective: merged properties and drop-ins
  kbi server start|stop|restart <server>  systemctl, as root
  kbi server reset <server> [--agent <user>]
                                        systemctl reset-failed on socket and service,
                                        then start the socket;
                                        --agent for per-agent servers such as core-fs
  kbi server logs <server> [-f]
  kbi server auth <server>              discovery, consent, seed credential, auth_hosts

AGENTS
  kbi agent add <user> [--servers=...]  create (useradd semantics) or adopt an account
  kbi agent remove <user> [--purge]     reverse of add; --purge removes a created account's home
  kbi agent grant|revoke <user> <server>
  kbi agent grant-exec|revoke-exec <user>
  kbi agent allow-path <user> <path> [--rw]
  kbi agent deny-path <user> <path>
  kbi agent network <user> none|proxied|full [--host host:port ...]
  kbi agent refresh <user>              re-resolve after changes made outside the CLI
  kbi agent list
  kbi agent sessions                    live connections and sessions

TIERS
  kbi tier set <server> <1|2>
  kbi tier get <server>
  kbi tier list
  kbi tier hide|unhide <server> <tool>

SAMPLING
  kbi sampling status
  kbi sampling budget <user>
  kbi sampling usage [--server=] [--agent=]
  kbi sampling enable <server>          edit the approval (Ring 2 requires an explicit flag)
  kbi sampling configure <provider> [--endpoint <url>]
                                        fallback provider: writes the sampling approval

POLICY
  kbi policy show <server>              approval record and effective policy
  kbi policy refresh <server>           policy resubmits requests; kbi-apply re-renders

DEBUG
  kbi shell <user>                      interactive MCP session as that agent
  kbi trace <user>                      live trace of an agent's messages
  kbi inspect <server>                  capabilities, tools, resources (from cache or live)
```

---

## 15. Implementation Phases

The CLI grows in every phase: each phase adds the commands its features need.

### Phase 0: Groundwork
- The `kbi-names`, `kbi-manifest` and `kbi-server` crates.
- One manifest definition replacing the duplicated structs in policy and registry.
- Warning cleanup.
- CI: warnings as errors; `systemd-analyze verify` with stub executables or `--root=`; the `%i`-only check; the router test harness.

### Phase 1: Kernel Core
- **Runtime:** router task with reader and writer tasks, bounded queues, `max_message_bytes`, handling of malformed and null-ID messages.
- **Handshakes on both sides:** server revision recorded, unsupported revisions closing the session.
- **Sessions** keyed by (agent, server).
- **Names:** wire-name mapping and URI rewriting across all defined fields.
- **Listings:** aggregation of tools, resources, resource templates and prompts with full pagination.
- **Capabilities:** only those implemented.
- **The `kbi connect` bridge.**

Tested with deterministic router tests and hand-crafted socket peers.

**Complete.** Because the router does no I/O, Phase 1 also built later phases' kernel logic (ADR-0025):
- from Phase 2: `Type=notify` and the audit stream;
- from Phase 3: peer credentials, the NSS lookup outside the router, root agents, same-UID access and several connections per agent;
- from Phase 5: routing to the per-agent core-fs socket and the exec gate;
- from Phase 6: the meta-tools, the no-argument view, `read_skill` with server instructions, and the fallback instructions;
- from Phase 10: progress, cancellation, subscriptions, `list_changed` fan-out and notification ownership checks.

### Phase 2: First End-to-End Path
- One native test server, built on the `kbi-server` crate, under real systemd units.
- Lifecycle: socket activation, lazy connect, idle release, the session cap, reconnect backoff and the listing cache.
- The kernel as `Type=notify`, with no required system servers.
- The audit stream to the journal.
- Failure reporting and `kbi server reset`.
- MCP logging: `logging/setLevel`, and server `notifications/message` to that session's agent and the journal (moved from Phase 10, ADR-0025).

Milestone: a client runs `kbi connect`, reaches the kernel, and calls `tools/call` on the server, on a live host. Live-host checks in a VM are verification, expected before the MVP.

**Complete**, with core-fs (read tools only) as the first server. Control sessions moved to Phase 7. The live checks, `scripts/live/phase2.py`, passed on Debian 13 (`scripts/live/README.md`).

### Phase 3: Identity and Permissions
Peer credentials, the NSS lookup, root agents, same-UID access and several connections per agent were built in Phase 1. What remains needs no kbi-apply (ADR-0025):
- Periodic re-resolution of connected agents' permissions every `policy_cache_ttl_secs`.
- Revocation in the router: sessions to lost servers closed, `list_changed` sent, and removed accounts disconnected.

**Complete.** The live checks, `scripts/live/phase3.py`, passed on Debian 13, with server and exec grants and revocations made with `gpasswd` and an account removed with `userdel` (`scripts/live/README.md`).

### Phase 4: kbi-apply
- **Sockets:** admin and units, with `Sockets=`.
- **Rendering:** typed request schemas; renderer with compiled-in templates and encoders, for shared servers and the per-agent template pair (ADR-0029 d14); ring floors; checks against approval and agent records; verify at apply time.
- **Outputs:** hashes, saved edits and `rerender`.
- **Packages:** strict tar reader, quarantine and digest-bound install.
- **Accounts:** userdb and shadow-utils back ends, record application, `kbi-apply-boot.service`, server accounts `kbi-mcp-<name>` (ADR-0020).
- **Kernel notifications:** the kernel control socket, re-resolution on notification, and `kbi agent refresh` (moved from Phase 3, ADR-0025).
- **Catalog:** installed packages join the kernel's catalog.
- **Platform install:** `kbi platform install`, run as root: platform accounts and runtime directories, the account back end and `home_base`, and the requirement checks: systemd version, systemd-resolved and its stub (ADR-0024), one filesystem for quarantine and packages (ADR-0010), and userdb only where nss-systemd and systemd-userdbd are active (ADR-0022).
- **Fuzzing and hostile fixtures from the start.**

The CLI gains `kbi agent` record commands.

### Phase 5: Per-agent Core-fs
- Read tools for every agent; `write_file` and `execute_command` behind the compiled-in exec gate.
- The account's home through `ProtectHome=tmpfs` and binds.
- The root template.
- Path grants.
- Terminating running commands when exec is revoked.
- Network modes `none` and `full`.

### Phase 6: Agent-gateway
The kernel side was built in Phase 1: the meta-tools, the no-argument view, `read_skill` with server instructions, tiers and hide lists through `kbi-tiers`, and the fallback instructions. What remains (ADR-0025):
- The agent-gateway server: profiles from tier classification, `hide` lists, and KBI instructions with untrusted-text handling.
- The kernel's profile request at connect and on change. The router holds an agent's `initialize` response until the profile arrives, with a timeout after which it uses the fallback.

### Phase 7: Policy, Registry and Install Flow
- **Registry:** quarantine validation and the catalog.
- **Policy:** construction of unit and profile requests from approved values.
- **CLI:** `kbi install`, `update` and `uninstall`; the review screen, including summaries, mapped names and plain-http warnings. The config file is written for every server, empty without keys (ADR-0029 d1).
- **kbi-apply:** enabling a server's socket at install and restarting it on update (ADR-0029 d13).
- **Removed:** policy's Revision 2 `unit_gen.rs`, together with `units/templates/` (ADR-0029 d15).
- **Kernel:** listing-cache fill after install, over a control session (ADR-0015 d3, d9). Control sessions are built here, as their first use (Phase 2 plan).

### Phase 8: Transports and Egress
- **Shim:**
  - one stdio child per connection;
  - one HTTP session per connection;
  - attribution by POST stream;
  - the `MCP-Protocol-Version` header;
  - loopback relay;
  - rotated tokens in StateDirectory.
- **Egress:** server and agent instances, the address table, private-destination ranges, `auth_hosts`, and the sampling server's network from its approval. DNS goes only to the systemd-resolved stub (ADR-0024); the spike's resolver checks pass on a target host before this phase starts.
- **Core-fs** proxied network mode.
- **kbi-apply:** `shim.toml`, the HTTP fields of the unit request, and `http-local` units (ADR-0029 d12); egress instances and `egress.toml`.
- **`kbi server auth`** with discovery.
- Node and Python stdio servers tested at Ring 2.

### Phase 9: Per-agent Packages
- `home_access` binds. The per-agent typed request and its template pair (`kbi-mcp-<name>@`) are rendered from Phase 4 (ADR-0029 d14).
- Instances enabled and disabled from agent records.
- Root-agent instances.
- Kernel routing by (agent, server) for packages: catalog entries mark per-agent instancing, and the routing target follows.
- Install review wording.

Builds on the core-fs sandbox (Phase 5) and the shim (Phase 8) (ADR-0020).

### Phase 10: Notifications (merged)
Built in Phase 1, except server logging (now Phase 2) and the cancellation of relayed requests (now Phase 11) (ADR-0025).

### Phase 11: Sampling and Elicitation
- **Attribution:** the attribution rules; serialization for servers that cannot correlate; Ring 2 ignoring server claims.
- **Profiles:** enforcement of every profile field; live profile reload.
- **Budgets** by identity.
- **Roots** forwarding.
- **Sampling server:** fallback through it.
- **Cancellation** of relayed requests (moved from Phase 10, ADR-0025).
- **Client capabilities** advertised per session from the agent's live connections (ADR-0014 d8).

### Phase 12: Operations Tooling
- `kbi doctor`: ownership table, foreign drop-ins, record differences, unknown keys, profile mismatches, and the platform requirements (systemd-resolved and its stub, ADR-0024).
- `kbi server show --effective`.
- `kbi status` with degraded system servers.
- `kbi trace` and `kbi inspect`.

### Phase 13: Tasks (deferred)
Implemented only when needed. Not advertised until then (ADR-0018 d3).

### Phase 14: Hardening
- **Fuzzing:** JSON-RPC parser, tar reader, renderer and encoders, shim HTTP client, egress address checks.
- **Security review** of attribution, ownership checks and the apply path.
- **Measurement** of router latency at realistic message sizes.
- **Verification** of Appendix A on the target systemd version.

---

## 16. Migration from Revision 2

Breaking changes for anything built against Revision 2 or the current tree:

- **tiers.yaml:** `tier1` is a list of `{server, tools}`. Gates for core-fs are compiled in, and `tier1_gated` is removed (ADR-0023). New `hide` lists. `agent_overrides` are keyed by username.
- **Separator:** the default namespace separator is `__`, not `/`. The sampling code's hardcoded `/` split is replaced by routing-table lookup.
- **Manifests:** `arguments:` is removed, as is the `confirmation` block. New fields: `mcp.correlation`, per-tool `elicitation`, an `elicitation` section, and `network.resolver`.
- **Sockets:** system servers move to `/run/kbi/system/`, and per-agent core-fs to `/run/kbi/agents/<user>/core-fs.sock`. `socket_pattern` is removed.
- **Agents:** no `agent-<name>` users or KBI UID range. Homes are no longer under `/var/lib/kbi/agents`.
- **kernel.toml:**
  - removed: `[boot]`, `[per_agent]`, `[security]`, `[tasks]`, `[systemd]`, `tool_collision`, `tool_name_max` and `server_name_max`;
  - added: `[paths]`, `[limits]`, `[permissions]`, `max_wire_name` and the session settings.
- **apply.toml:** `[staging]` and the UID range are removed.
- **Files:** `/etc/kbi/servers/` is replaced by `/etc/kbi/config/` and `/etc/kbi/generated/`. Packages move to `/var/lib/kbi/packages/<server>/<digest>/`.
- **Removed components and code:**
  - the polkit rule;
  - the `kbi-apply-accounts` socket and group;
  - the staging modules;
  - the registry's install, update and uninstall tools and `repository.rs` copy code;
  - agent-gateway's account tools, `user_mgmt.rs` and `group_resolve.rs`;
  - policy's `unit_gen.rs` and templates, which move into kbi-apply.
- **Sampling profiles:** `heuristic_inspection` and `confirmation` are removed. An elicitation block is added.
- **Server identity:** installed and system servers no longer use DynamicUser. Shared servers run as `kbi-mcp-<name>`, and system servers as `kbi-policy` and the others. Server state leaves `/var/lib/private`. The ring floors change accordingly.
- **Quarantine** is 0755, and the registry's read-only mount is gone.
- **Approval records** gain `instancing` and `home_access`. Private destinations become `{host, port, range}` entries. The sampling server gains its own approval record.
- **Kernel internals:** the `Arc<Mutex<Kernel>>` model is replaced by the router task. `RequestId` gains a null form for responses.

---

## Appendix A: Items to Verify

Each item is to be confirmed on the target systemd version (250 or later) or with target clients before or during the phase that depends on it.

So far the systemd items have been checked only on Debian 13 with systemd 257 (ADR-0022). Still to run: the resolver checks on a host with systemd-resolved, and the userdb check on a Debian host with `systemd-userdbd` installed (ADR-0041); see `scripts/spikes/README.md`. systemd-resolved is required (ADR-0024), so the resolver checks must pass on a target host before Phase 8.

**systemd and units**
- `Accept=no` sockets pass the listening socket through sd_listen_fds. **Verified** (audit).
- Template sockets (`kbi-core-fs@`, `kbi-egress@`, `kbi-agent-egress@`) activate the matching service instance. Standard behaviour, low risk. **Verified** for `kbi-core-fs@` by the Phase 2 live run, including idle exit and reactivation (`scripts/live/README.md`).
- `ListenStream=` under `/run/kbi/agents/<user>/` creates the directory with `DirectoryMode=`, with modes that let the kernel connect (ADR-0011). **Verified** by the Phase 2 live run: `kbi-core-fs@<user>.socket` created the directory, and the kernel connected as `kbi-kernel` (`scripts/live/README.md`).
- `BindReadOnlyPaths=` into the unit's own `RuntimeDirectory=` works for service accounts, per-agent instances and core-fs, and `connect()` succeeds through the bind (ADR-0012). **Verified** for a static account and a dynamic user, including that the directory is unreachable without the bind (ADR-0022).
- `IPAddressAllow=127.0.0.53/32` together with `IPAddressDeny=any`, or with the egress deny table, permits resolution over UDP and TCP (ADR-0012). **Required before Phase 8** (ADR-0024); not yet run, because the Debian 13 host had no systemd-resolved.
- At Ring 2, `TemporaryFileSystem=/var:ro` combined with `StateDirectory=`, the package bind, a static `User=` and `PrivateUsers=` behaves as intended (audit E, ADR-0012). **Verified** (ADR-0022).
- systemd creates `StateDirectory=` with correct ownership for a static `User=`, including a kept directory from a previous account (ADR-0020). **Verified** (ADR-0022): ownership is adjusted recursively when the account changes.
- Template units rendered into `/etc/systemd/system` with `User=%i` instantiate correctly for every username accepted under ADR-0011 d7 (ADR-0020). **Verified** for an ordinary username (ADR-0022). Other accepted forms remain.
- Path grants beneath hidden directories (ADR-0028). The mechanisms were tested on scratch directories in the user manager. To confirm in the system manager: a shared server with `ProtectHome=tmpfs` and a bind beneath `/home`; a Ring 2 server with `TemporaryFileSystem=/srv:ro` and a bind beneath `/srv`; a Ring 2 bind beneath `/var`. To confirm in the system manager on the Phase 4 live run.
- The effective authority of a root-run per-agent instance with an empty capability bounding set, `ProtectSystem=strict` and `ProtectHome=tmpfs` (ADR-0020).
- A drop-in adding `IPAddressAllow=` to an egress unit with the deny table permits exactly the approved range (ADR-0021).
- The sampling server's network drop-in works on top of the shipped unit, in both proxied and direct forms (ADR-0021).
- `Sockets=` with two `FileDescriptorName=` sockets delivers both to kbi-apply and to the kernel (ADR-0012). **Verified** (ADR-0022).
- `Wants=` on system sockets with `Type=notify` gives the intended boot ordering (ADR-0017).
- systemd quoting and escaping for `ExecStart=` and `Environment=` (`%`, `$`) round-trip through `systemctl show` (ADR-0008).
- `systemd-analyze verify` runs inside kbi-apply's sandbox against the live unit directory (ADR-0008).
- `DropInPaths` and unit properties are sufficient for `kbi server show --effective` (ADR-0008).
- An instance-specific unit file (`kbi-core-fs@root.service`) takes precedence over the template. **Verified** (ADR-0022).
- `ProtectHome=tmpfs` with `BindPaths=` of the home directory exposes exactly that directory, including for symlinked homes and homes on other mounts (ADR-0014). **Verified** for a home under `/home` (ADR-0022). Symlinked homes and homes on other mounts remain.
- LoadCredential reads 0600 root sources inside 0700 directories for static service accounts and DynamicUser services (ADR-0010).
- Quarantine and packages are on one filesystem, so the install rename is atomic. Platform install checks this (ADR-0010).
- A server's `StateDirectory=` persists across restarts and package updates (ADR-0016).
- Running `execute_command` processes can be terminated on exec revocation without stopping the core-fs instance (ADR-0009).

**Accounts**
- userdb and shadow-utils back ends create system accounts from the system UID range for `kbi-mcp-<name>` (ADR-0020).
- userdb record format and naming (`.user`, `.group`, `.membership`). nss-systemd resolves them for `getpwuid`, `getgrouplist`, `User=` and `SupplementaryGroups=`, and picks up new files without a restart (ADR-0009). Applies only when root chooses the userdb back end. On Debian 13 with systemd 257, drop-ins did not resolve without systemd-userdbd (ADR-0022).
- systemd's username rules for `User=` (ADR-0011).
- SO_PEERCRED reports the bridge's credentials under `run0`, `sudo -u` and lingering user services (ADR-0014).
- Core-fs behaves correctly for an adopted account with a login shell and an existing home (ADR-0011).

**MCP and clients**
- Streamable HTTP: server requests related to a client request arrive only on that POST's stream. What the specification permits on the GET stream (ADR-0007).
- `_meta` key conventions (`dev.kbi/…`) and the exact related-task key (ADR-0007).
- SDK access to the handler's request ID, so the `kbi-server` crate can echo it (ADR-0007).
- The URI-bearing fields and content types in tool, prompt, sampling and completion messages (ADR-0013).
- Clients treat `kbi://…` URIs as opaque and do not normalize `//`, `?` or `#` (ADR-0013).
- The tool-name limits of the LLM APIs behind target clients, to confirm `max_wire_name = 64` (ADR-0013).
- Clients preserve `_meta` on tools, prompts and resources (ADR-0013).
- How target clients present `instructions` to the model, and whether they truncate it (ADR-0019).
- Which target clients declare `sampling`, `elicitation` and `roots` (ADR-0007).
- The `kbi connect` bridge works with Claude Code and at least one other client (ADR-0014).
- The authorization discovery sequence, and the hosts contacted on refresh (ADR-0016).
- The common tools (git, cargo, pip, npm, curl, Node and Python HTTP libraries) honour proxy variables through the loopback relay (ADR-0016).

**Measurements**
- Router latency per message at realistic sizes (ADR-0017).
- `max_message_bytes` chosen from real tool results (ADR-0017).
- Memory per stdio child under the session cap (ADR-0007).
- Node and Python packages unpack within the tar rules and limits (ADR-0010).
- Additional syscalls needed by real Ring 2 runtimes (ADR-0012).
- Listing caches survive revision changes in listing shape (ADR-0015).

**Open design items** (see kbi-decision-register.md section 24)
- Sampling confirmation.
- Budget persistence.
- Disclosing agent identity to servers.
- Opt-in per-session instancing.
- Parallel single-flight sessions.
- Self-view meta-tools.
- A non-root admin role.
- Transient units.
- Separate write and exec gates.
- Sampling content inspection.
- Package provenance.
- Tasks.
- A live resource for KBI instructions.
- Support for more than one MCP revision.

---

## Appendix B: Decision Records

| ADR | Title |
|---|---|
| 0001 | Server socket and service model |
| 0002 | Unit validation, scoped kernel privileges, and the kbi-apply helper |
| 0003 | Per-agent core-fs instances and gated Tier 1 tools |
| 0004 | Wire format for namespaced names |
| 0005 | Transport adapters and the egress proxy |
| 0006 | Component inventory, boot sequence, and documentation amendments |
| 0007 | One MCP session per agent and server, and request attribution |
| 0008 | kbi-apply renders units from typed requests |
| 0009 | Account changes come only from root, and revocation is immediate |
| 0010 | Single-writer file ownership, package installation, and server lifecycle flows |
| 0011 | Socket layout, server name uniqueness, and agents as ordinary Linux accounts |
| 0012 | Unit and configuration corrections |
| 0013 | Wire-name mapping and resource URI rewriting |
| 0014 | Agent identity, the client bridge, and core-fs for any account |
| 0015 | Server listings and live tools |
| 0016 | Network access for agents, and remote server authorization |
| 0017 | Kernel runtime: single router task, lazy system servers, and failure reporting |
| 0018 | Kernel protocol conformance and honest configuration |
| 0019 | Agent-gateway's role and KBI's instructions to clients |
| 0020 | Server identity: static service accounts and per-agent instancing |
| 0021 | Quarantine access, the sampling server's network, and approved private destinations |
| 0022 | systemd verification results, shadow-utils as the default account back end, and the minimum wire budget |
| 0023 | Remove `tier1_gated` from tiers.yaml |
| 0024 | systemd-resolved is a platform requirement |
| 0025 | The phase plan after Phase 1 |
| 0026 | Decisions made while implementing Phases 1 and 2 |
| 0027 | kbi-apply's YAML rule, and the kernel's generated catalog |
| 0028 | Path grants beneath hidden directories, and capabilities at Ring 0 |
| 0029 | Decisions made while implementing Phase 4a section 4 (rendering) |
| 0030 | Decisions made while implementing Phase 4a section 1 (the kbi-apply crate and its protocol) |
| 0031 | Decisions made while implementing Phase 4a section 2 (writing outputs) |
| 0032 | Decisions made while implementing Phase 4a section 3 (typed requests and checks) |
| 0033 | Decisions made in Phase 1 (kernel core) |
| 0034 | Decisions made in Phase 2 (first end-to-end path) |
| 0035 | Phase 3 plan decisions (identity and permissions) |
| 0036 | Decisions made while implementing Phase 3 section 1 (periodic re-resolution) |
| 0037 | Decisions made while implementing Phase 3 section 2 (applying a change) |
| 0038 | Decisions made while implementing Phase 3 section 3 (removed accounts, failed lookups and the lookup timeout) |
| 0039 | Decisions made while implementing Phase 3 section 4 (live-host checks), and the fix found by its first run |
| 0040 | Phase 4 plan design decisions 3 to 8 |
| 0041 | Fedora is not a target distribution |
| 0042 | Details filled in when Revision 3 was assembled |
| 0043 | Root's decisions for Phase 4a section 5 (packages), before coding |
| 0044 | Decisions made while implementing Phase 4a section 5 (packages) |

ADR-0001 to ADR-0006 are in docs/adr/kbi-adr-package-1.md. ADR-0007 to ADR-0044 are individual files in docs/adr/. The decisions currently in force are listed by topic in docs/adr/kbi-decision-register.md, and the audit that led to Revision 3 is docs/adr/kbi-audit-2026-10-20.md.
