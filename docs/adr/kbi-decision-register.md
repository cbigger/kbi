# KBI Decision Register

Date: 2026-11-05
Purpose: a single list of the decisions currently in force across ADR-0001 to ADR-0044, organized by topic, as the reference for architecture.md Revision 3. The ADRs remain the authoritative record and are unchanged. Each entry cites its source as `ADR-number dN`, meaning decision N of that ADR. Where a later ADR changed an earlier one, only the current form is listed, and the superseded form appears in section 25.

Sections 26 and 27 list details that Revision 3 fills in without an ADR, and inconsistencies noticed while compiling this register. They need review.

---

## 1. Purpose and principles

| Decision | Source |
|---|---|
| KBI keeps the client's context small while giving access to every permitted server: a short directly listed tool set, a map of everything else, and detail on demand. Changes that affect what a client sees are judged against this. | 0019 d1 |
| Root is root. The security model protects against non-root components (untrusted servers, packages, agents, compromised unprivileged KBI components), never against root. KBI never refuses, taints or penalizes the results of root's own changes. | 0008 context and alternatives, 0009 context and alternatives, 0014 d12; restated as a principle for Revision 3 |
| Follow Linux conventions: agent accounts behave like ordinary accounts, `useradd` and `userdel` semantics apply, and systemd customization is respected. | 0011 context and d6 to d10, 0008 d18 |
| The kernel is mechanism (routing, enforcement, attribution, delivery). Policy and presentation live in servers. | 0019 alternatives, 0017 d4 |
| The target is personal Linux desktops: one agent account and its sub-agents, with a modest number of servers. | 0017 context |

## 2. Components

| Decision | Source |
|---|---|
| One message router (the kernel) plus three single-purpose helpers that are not MCP servers: kbi-apply, kbi-shim and kbi-egress. | 0006 d1 |
| The `kbi` CLI includes `kbi connect`, a stdio bridge for MCP clients. | 0014 d1 |
| System servers: policy, registry, sampling and agent-gateway (shared), and core-fs (one instance per agent). | 0003 d1, 0017 d7 |
| Shared crates: `kbi-names` (server-name grammar, shipped-name list, username check, derived socket paths and unit names), `kbi-manifest` (one manifest definition, replacing the duplicated structs), `kbi-tiers` (one tiers.yaml definition, for the kernel, agent-gateway and the CLI), and the KBI server helper crate `kbi-server` (sd_listen_fds, multiple sessions, correlation echo). | 0011 d13; kernel-defect review (manifest crate); 0007 d2 and d11; Phase 1 (kbi-tiers) |
| There is no development or non-systemd running mode. The kernel takes its sockets from systemd and uses the fixed `/run/kbi` layout; `kbi connect` has no socket override. Only the test suite runs the driver on temporary paths, through its parameters. | 0026 d4 |
| The kernel is an I/O-free router, `Router::handle(Input) -> Vec<Output>`, inside an async driver that does all I/O. The old kernel was rewritten in place. | 0033 d1, d2 |
| kbi-apply's functions take their directories, and the UID treated as root, as parameters for the test suite only; what needs root is checked live in a VM. | 0040 d6 |
| System-server tool sets: policy keeps `build_requests` (root CLI only) and `show_policy`; the registry keeps `validate_package`, `search`, `get_manifest`, `list_installed` and `forget` (root CLI only); agent-gateway exposes no tools beyond the kernel's profile request, and `group_resolve.rs` is dropped. | 0042 d14 |

## 3. Server transport contract

| Decision | Source |
|---|---|
| Sockets are `Accept=no`. Stdin is null, stdout and stderr go to the journal, and the listening descriptor is named `mcp` (sd_listen_fds). | 0001 d1 and d2 |
| A native server accepts any number of connections, and each connection is an independent MCP session. | 0007 d2 |
| Framing is newline-delimited JSON-RPC, the same as MCP stdio framing. | 0001 d3 |
| Server sockets are mode 0660, group `kbi-system`. Only the kernel and root can connect. | 0001 d2, Revision 2 conventions |
| Transports are socket, stdio and http (local or remote). Stdio and http servers run behind kbi-shim. | 0005 d1 to d5 |
| The shim starts one stdio child per kernel connection. A child that exits closes only its own connection, and the shim exits when no connections remain. | 0007 d3 |
| The shim holds one Streamable HTTP session per kernel connection. | 0007 d4 |
| Ring 2 allows socket and stdio transports only, with network mode `none`. Remote HTTP and direct or proxied network access require Ring 1 or higher. | 0005 d9 |

## 4. Socket and unit naming

| Socket | Path | Source |
|---|---|---|
| Agent listener | `/run/kbi/kernel.sock` (0660 root:kbi-agents) | Revision 2, 0014 d3 |
| Kernel control | `/run/kbi/kernel-control.sock` (0600, owner kbi-kernel; peer must be uid 0) | 0009 d12 |
| kbi-apply units | `/run/kbi/apply-units.sock` (0660 root:kbi-apply-units) | Revision 2, 0008 d10 |
| kbi-apply admin | `/run/kbi/apply-admin.sock` (0600 root; peer must be uid 0) | 0009 d4 |
| System servers | `/run/kbi/system/<name>.sock` | 0011 d1 |
| Installed servers | `/run/kbi/servers/<name>.sock` | 0011 d1 |
| Per-agent core-fs | `/run/kbi/agents/<user>/core-fs.sock` | 0011 d1, 0014 d13 |
| Per-agent installed servers | `/run/kbi/agents/<user>/<server>.sock`, units `kbi-mcp-<server>@<user>` | 0020 d13 |
| Server egress | `/run/kbi/egress/servers/<server>.sock`, unit `kbi-egress@<server>` | 0011 d1, 0012 d1 |
| Agent egress | `/run/kbi/egress/agents/<user>.sock`, unit `kbi-agent-egress@<user>` | 0011 d1, 0016 d3 |

- `socket_pattern` is removed. Socket paths are fixed by the platform. (0011 d2)
- Unit templates use `%i`, never `%I`, enforced by CI. (0011 d12)
- Per-agent units use the username as the instance name and run with `User=%i`. (0011 d11)

## 5. Names on the wire

| Decision | Source |
|---|---|
| Server names: lowercase letters and digits, single internal hyphens, starting with a letter, at most 20 characters, no underscores. | 0004 d2, 0011 d3, 0013 d9 |
| Server names are unique. The shipped servers occupy `policy`, `registry`, `sampling`, `agent-gw` and `core-fs`. No other names are reserved. | 0011 d4 |
| One server instance per package. Installing a package again under another name (`--as`) is not supported. | 0011 d5 |
| Tool and prompt wire names are `<server>__<name>`. A name that is valid and fits the budget passes through unchanged. Any other name is mapped: invalid characters become `_`, `_<first 6 hex of SHA-256 of the original name>` is appended, and the result is truncated to fit. The mapping depends only on the server and original name. | 0013 d1 to d4 |
| A mapped-name collision gets a 12-character hash and is reported. No tool is excluded. | 0013 d5 |
| The original name of a mapped tool or prompt is exposed in its `_meta` as `dev.kbi/originalName`. `list_namespace_tools` gives the original name of every tool. The install review shows mapped names. | 0013 d6 and d7, 0026 d3 |
| `max_wire_name` defaults to 64; the minimum is 34, so the collision fallback always fits. | 0013 d8, 0022 d8 |
| The routing table is authoritative. Splitting on the first `__` is used only as a fallback. | 0013 d10 |
| The default separator is `__` (validated). | 0004 d6, 0018 d11 |
| Duplicate names within one server: the first listed wins, duplicates are reported, and there is no `tool_collision` setting. | 0018 d12 |
| Logs and the CLI show the readable `server/tool` form. | 0004 d1 |
| Resource URIs become `kbi://<server>/<original verbatim>`. Reversal is textual: the server name runs up to the first `/`. Templates survive. | 0013 d12 to d14 |
| Outbound rewriting covers resource lists and template lists, `resources/read` contents, `resources/updated`, `resource_link` and embedded resources in tool results, prompt results and relayed sampling, and completion references. | 0013 d15 |
| Inbound reversal covers read, subscribe and unsubscribe, completion `ref/resource`, and `ref/prompt`. | 0013 d16 |
| Tool arguments and `structuredContent` are never rewritten. Rewritten links carry `_meta["dev.kbi/originalUri"]`. Only known block types are touched. | 0013 d17 to d19 |
| `read_skill` addresses servers by plain server name. | 0004 d5 |

## 6. Sessions and connection lifecycle

| Decision | Source |
|---|---|
| One MCP session per (agent, server), each with its own initialize. | 0007 d1 |
| Session cap: 4 by default (Ring 2: 2), set in kernel.toml. The approval record may raise it. When the cap is reached, the least recently used idle session is closed; otherwise the request is queued until the connect timeout. | 0007 d5 |
| Idle release per session (no in-flight requests, tasks or subscriptions). A server or shim exits when its last connection closes. | 0007 d6, 0001 d7 |
| The state machine (disconnected, connecting, ready, draining) is per session. | 0007 d6 |
| Connection loss is handled per session: that session's requests and relays fail. Reconnection with backoff happens only when that agent next needs the server. | 0007 d7 |
| Backoff starts at 1 s and doubles to a 30 s cap. Idle timeout is 300 s. | 0001 d6 and d7 (proposals, kept) |
| While cooling down, a request fails at once with the last failure's reason and the time until the next attempt. A ready session that ends, and a wait for a slot that times out, do not cool down. A cancelled request does not keep a session from idling. A shared server's cap comes from its catalog entry. | 0034 d2 to d4 |
| Control sessions are kernel-only, advertise no client capabilities, are used for listings and health, are available for any server, are opened when needed, are idle-released, and do not count toward the cap. | 0007 d8 as amended by 0015 d9 and 0017 d8 |
| Listings are server-wide, and servers must not vary them by session. They are fetched over the session of the agent that needs them, for every server; a `list_changed` on any session triggers one refresh, over that session. Control sessions are used only where no agent session exists (the install-time cache fill). | 0007 d9, 0026 d2 |
| Every server is lazy and socket-activated, including the system servers. No system server is required for boot. The kernel signals `READY=1` once its own sockets are open and its state is loaded. | 0017 d7 |

## 7. Capabilities

| Decision | Source |
|---|---|
| Toward a server session, the kernel advertises `sampling` if any of the agent's connections declared it or fallback is configured and allowed. It advertises `elicitation` only if declared. It advertises `roots` only if declared and the approval has `forward_roots`. | 0007 d10, 0014 d8 |
| The kernel identifies itself as the KBI kernel in `clientInfo` and does not disclose the agent's identity. | 0007 d10 |
| The kernel advertises only implemented capabilities, and a test checks each one against a handler. | 0018 d1 |
| Resources and prompts are fully implemented in Phase 1. | 0018 d2 |
| Tasks are deferred and not advertised. | 0018 d3 |

## 8. Attribution and ownership

| Decision | Source |
|---|---|
| Invariant: every message has an owning session and, where it matters, an owning request. Anything that cannot be attributed is refused, never guessed. | 0007 |
| Attribution order for sampling and elicitation: (1) related-task metadata (inactive until tasks exist); (2) `_meta["dev.kbi/relatedRequestId"]` naming a pending `tools/call`, `prompts/get` or `resources/read` on that session; (3) exactly one such request in flight. Otherwise the request gets an error and is audited. | 0007 d11, 0018 d3 |
| Manifest field `mcp.correlation: echo or none`, default `none`. Native KBI servers declare `echo`. HTTP servers behind the shim count as `echo`, because the shim supplies the ID from the POST stream. | 0007 d12 |
| Servers that cannot correlate and have sampling or elicitation enabled get one in-flight request per session, with a 60 s queue timeout. | 0007 d13 |
| Ring 2 ignores rules 1 and 2: every Ring 2 server is treated as `none` and serialized. | 0007 d14 |
| The echo is for correctness, not a security boundary. | 0007 d15 |
| An agent's response is accepted only if it matches a mapping sent to that connection with that method. Otherwise it is dropped and audited, and no mapping is removed. | 0007 d16 |
| Progress, cancellation, `resources/updated` and logging notifications are accepted only for state owned by the session they arrive on. | 0007 d17 |
| Cancellation propagates to relayed sampling and elicitation. | 0007 d18 |
| Subscriptions are per session, with reference counting within the session. A session with subscriptions is not idle-released. | 0007 d19 |
| Budgets and rate limits are keyed by agent identity and server, and survive reconnects. Rounds are counted per originating request. `max_concurrent` applies per agent and server. | 0007 d20, 0018 d8 |
| All connections from one account are the same agent and share sessions, permissions, core-fs and budgets. | 0014 d6 |
| A relayed request goes to the connection that sent the originating request. If that connection lacks the capability, fallback sampling is used if allowed; otherwise the server gets an error. | 0014 d7 |
| `roots/list` is answered by the originating connection, or else by the longest-lived connection that declared roots. | 0014 d9 |

## 9. Sampling, elicitation and roots

| Decision | Source |
|---|---|
| Sampling and elicitation reach only the session's agent, after profile checks: allow-list, rounds, budget, tool-use policy and content policy. | 0007 d21 |
| Elicitation is declared per tool like sampling, is denied at Ring 2 by default, and has an `elicitation` block in the profile. | 0007 d21, 0015 d1 |
| `roots/list` is forwarded when roots were advertised; otherwise the kernel returns an empty list. An agent's `roots/list_changed` goes only to that agent's sessions. | 0007 d22 |
| `allowed_in_response` is enforced: when false, `tool_use` blocks in a sampling request are rejected. | 0018 d7 |
| `heuristic_inspection` is removed until content inspection has a design. | 0018 d9 |
| Every profile field has an enforcement test or is not shipped. | 0018 d10 |
| Tool-use validation looks names up in the routing table and never splits on a separator. | 0018 d11 |
| Cross-service tool use in sampling is never allowed. Scope is at most the server's own tools. | Revision 2 manifest and profile, README |
| Profiles are written by kbi-apply from policy's typed request, checked against the approval's sampling and elicitation scope, reloaded live on notification, and Ring 2 has them disabled unless approved. | 0010 d3 and d17 |
| The `confirmation` block is absent from the manifest and profile schemas until its enforcement is decided (section 24). | 0042 d13 |

## 10. Kernel runtime

| Decision | Source |
|---|---|
| A single router task owns all state. There is no mutex. The router handles one input at a time. | 0017 d1 |
| Each connection has a reader and a writer task. Readers enforce `max_message_bytes` (16 MiB proposal). Malformed or oversized messages get an error, are dropped, and the connection stays open. Writers drain a bounded queue (1024 proposal). | 0017 d2 |
| The router never does I/O. A full writer queue closes only that connection, with an audit record. | 0017 d3 |
| Blocking work (NSS lookups, file reads, D-Bus queries) and timers run outside the router and return results as messages. | 0017 d4 |
| Every security decision is audited to the journal in order. The audit queue is the only place the router waits. | 0017 d5 |
| Router logic is tested deterministically. | 0017 d6 |
| When a system server is down, the kernel degrades: without agent-gateway it uses default tiers and plain KBI instructions; without sampling, or with no sampling provider configured, fallback is unavailable; without policy or registry, install operations fail. | 0017 d9, 0019 d10, 0021 d7 |
| On a failed connection, the kernel reads the unit state from systemd over D-Bus (read-only) and returns an error that names the cause. `kbi server reset` runs `reset-failed` on the socket and service, then starts the socket, which a start-limit failure leaves stopped. | 0017 d10 and d11, 0026 d1 |
| Failure diagnosis uses `LoadUnit`, unprivileged, and gives up after 2 s. A server that dies before finishing `initialize` is reported as a closed session. Server log messages are journaled under `kbi::server`; each session gets the most verbose level its account's connections asked for, and a connection that never set a level gets none. | 0034 d9 to d11 |
| Sampling, elicitation and roots are not advertised to servers and are refused, with an audit record, until Phase 11. A server's `notifications/cancelled` is dropped and audited until then. | 0033 d3, d11 |
| The kernel has no polkit grant and never controls units. | 0012 d13 |

## 11. Protocol conformance

| Decision | Source |
|---|---|
| Server listings are fetched across every page, capped at 100 pages and 10,000 entries (proposals). Hitting a cap is reported. | 0018 d4 |
| Agents get a single page with no cursor. | 0018 d5 |
| Null-ID error responses are logged, audited and dropped, and the connection stays open. The kernel sends null-ID errors for unparseable input. | 0018 d6 |
| Server sessions record the revision the server negotiated, and the shim sends it in `MCP-Protocol-Version`. An unsupported revision closes the session, with a reason. | 0018 d14 |
| Agent connections answer with the single supported revision, `2025-11-25`. | 0018 d15 |

## 12. Identity, accounts and groups

| Decision | Source |
|---|---|
| An agent is any Linux account root makes an agent. `kbi agent add <user>` creates the account, as `useradd` would, or adopts an existing one. No prefix or KBI grammar applies. The username only has to be valid for the system and for systemd's `User=`. | 0011 d6 and d7 |
| IDs are allocated by the system (`login.defs` or the userdb equivalent), with no KBI range. Freed IDs may be reused. | 0011 d8 |
| Removal reverses how the agent was added: a created account is deleted like `userdel` (home kept unless `--purge`); an adopted account loses only KBI's memberships, core-fs instance and record. | 0011 d9 |
| An existing home directory is reused with a warning, no skeleton files and unchanged ownership. | 0011 d10 |
| Agent records live at `/etc/kbi/agents/<user>.toml` (0600 root). A record lists servers, exec, path grants, network mode, limits and any extra groups (unrestricted), with optional shell and home overrides and a "created by KBI" flag. | 0009 d2, 0011 d9, 0016 d1 |
| Only the root CLI writes records. It then asks kbi-apply to apply them over the admin socket. | 0009 d3 and d4 |
| The CLI warns, but does not refuse, when a record grants a group that bypasses the kernel (`kbi-system`, `kbi-apply-units`). | 0009 d5 |
| kbi-apply applies records at boot and on request: it creates what is missing, adds the listed memberships, and removes memberships the previous version of the record listed. It never reverts root's other changes. Differences are reported only by `kbi doctor`. | 0009 d7 and d8 |
| The kernel reads groups itself through NSS, from the SO_PEERCRED UID. It serves any peer able to connect to `kernel.sock` (members of `kbi-agents`, and root). There is no UID range check. Root has full access. A peer with the kernel's own UID has every server, as documented, intended behaviour. | 0009 d9 and d10, 0018 d16 |
| Account and installation changes are not exposed as MCP tools. | 0009 d11 |
| After applying a change, kbi-apply notifies the kernel over the control socket. The kernel then re-resolves the agent, closes lost sessions, sends `list_changed`, kills exec commands if exec was revoked, and closes connections if the agent was removed. Manual changes take effect at next connect, on `kbi agent refresh`, or at `policy_cache_ttl_secs` (300). | 0009 d12 |
| Re-resolution is per account, on one timer that runs while any resolved agent is connected, with one lookup per account at a time; a result replaces the account's whole permission set on every resolved connection. | 0035 d1, d2, 0036 |
| Applying a change: lost servers' sessions close and their requests fail with -32003; revoked exec cancels gated calls (-32003 to the agent, `notifications/cancelled` to core-fs); a rename closes per-agent sessions (-32603); any change sends all three `list_changed` and writes `permissions-changed`; an identical set does neither. | 0035 d4, d5, 0037 |
| Removal is a UID that had a passwd entry and has none; every connection is closed and `agent-removed` written. A failed refresh lookup keeps permissions and writes `permissions-lookup-failed`. Every lookup has a 10 s timeout, a compiled-in constant; at connect, a failed or timed-out lookup refuses the connection. | 0035 d3, d6, 0038 |
| Control-socket messages are one-way JSON lines: `agent-changed {user}`, `agent-removed {user}` and `server-changed {server}`. `kbi agent refresh` sends `agent-changed` directly. | 0040 d4 |
| Removing a server removes it from every record before its group is deleted. | 0009 d13 |
| Storage is shadow-utils by default: ordinary `/etc/passwd`, `/etc/group` and `/etc/shadow` entries that root manages with the standard tools. Userdb is an option root chooses at platform install, offered only when nss-systemd is configured for `passwd` and `group` and `systemd-userdbd` is active. The installer reports its choice. | 0009 d14 and d15 as amended by 0022 d4 and d5 |
| kbi-apply drives shadow-utils with its own tools (`useradd`, `usermod`, `gpasswd`, `groupadd`, `userdel`), with fixed argument lists and validated names, never through a shell. | 0040 d5 |
| Platform accounts are created through `sysusers.d`: `kbi-kernel`, `kbi-system`, `kbi-agents`, `kbi-exec`, `kbi-apply-units`. | 0009 d16 |
| The `kbi-apply-accounts` socket and group are removed. | 0009 d1 |

## 12a. Server identity

| Decision | Source |
|---|---|
| Identity and ring are independent. Identity is the account a server runs under; the ring is how tightly it is sandboxed. Installed servers declare `runtime.instancing: shared` (the default) or `per-agent`, and root approves it. | 0020 d1 |
| Shared installed servers run as a static system account `kbi-mcp-<name>`, created by kbi-apply at install through the ADR-0009 back end: system-range UID, home = state directory, `nologin`, never in `kbi-agents`. | 0020 d2, d9 |
| System servers run as static sysusers.d accounts: `kbi-policy`, `kbi-registry`, `kbi-sampling`, `kbi-agent-gw`. Policy keeps `SupplementaryGroups=kbi-apply-units`. | 0020 d3 |
| Egress instances keep DynamicUser, because they are stateless. The kernel, kbi-apply and core-fs are unchanged. | 0020 d4, d5 |
| State: `StateDirectory=kbi/servers/<name>` (Ring 2: `kbi/sandbox/<name>`), owned by the server account, mode 0700, with no `/var/lib/private`. | 0020 d7 |
| Root may grant server accounts access with ordinary tools. KBI never reverts this, and `kbi doctor` reports it. | 0020 d8 |
| Uninstall removes the account and keeps state unless `--purge` (`userdel` and `userdel -r`). A reinstall reassigns kept state to the new account and reports it. | 0020 d10, d11 |
| Per-agent packages: approved with `instancing: per-agent` and `home_access: none, read-only or read-write`. Ring 2 allows `none` or `read-only`. The install review states that the server runs with the agent's file access. | 0020 d12 |
| Per-agent units: kbi-apply renders templates `kbi-mcp-<name>@.{socket,service}`. The socket is `/run/kbi/agents/<user>/<name>.sock`. The service runs as `User=%i` with the ring sandbox, `ProtectHome=tmpfs` and the home bound per `home_access`. Network follows the approval, through the server's single `kbi-egress@<name>`. State is in `kbi/per-agent/<name>/%i`. | 0020 d13 |
| Instances follow agent records: enabled for agents whose record lists the server, and disabled on removal. Uninstall disables every instance. | 0020 d14 |
| A root agent's per-agent instance runs as root with the ring sandbox, because package code is a non-root threat. | 0020 d15 |
| Per-agent servers are routed by (agent, server). Attribution and serialization rules apply. There is no session cap. | 0020 d16 |

## 13. Connecting clients

| Decision | Source |
|---|---|
| `kbi connect` relays stdio to and from `kernel.sock` without interpreting messages. Clients configure it as one stdio MCP server, and identity follows the account that launched the client. | 0014 d1 to d3 |
| `kbi connect` exits when either side closes, even with its stdin still open. | 0014 d1, 0039 d10 |
| KBI does not launch agents. Ordinary Linux methods are documented, with an example headless unit in the docs only. | 0014 d4 and d5 |

## 14. Agent-gateway, tiers and KBI instructions

| Decision | Source |
|---|---|
| "System prompt" in earlier documents means KBI instructions: the per-agent `instructions` in the kernel's initialize result. | 0019 d2 |
| Agent-gateway is read-only. It assembles each agent's profile (tier placement plus KBI instructions) deterministically from: the permitted servers (supplied by the kernel), whether the agent has exec, `tiers.yaml`, and manifest summaries. | 0009 d1, 0019 d3 and d4 |
| The kernel requests the profile at connect and on change, delivers the instructions in `initialize`, and enforces tiers and the exec gate. Tier changes reach the client as `tools/list_changed`. Instructions stay fixed for the connection. | 0019 d5 |
| Instructions content: what KBI is, Tier 2 namespaces with summaries, how to use the meta-tools, and that calling `list_namespace_tools` with no argument returns current namespaces. No Tier 1 schemas. | 0019 d6 and d7 |
| A downstream server's own instructions are returned only with `read_skill` and with `list_namespace_tools` for that namespace. | 0019 d8 |
| Untrusted text: summaries are single-line, plain, capped at 120 characters (proposal), quoted and delimited, and shown at install. Downstream instructions are capped at 8 KiB (proposal). | 0019 d9 |
| When agent-gateway is down, the kernel reads `tiers.yaml` and builds plain instructions. | 0019 d10 |
| `tiers.yaml` is read by agent-gateway. The kernel reads it only for the fallback. | 0019 d11 |
| The exec gate on core-fs `write_file` and `execute_command` is compiled into the kernel and is the only tool-level gate. `tiers.yaml` controls placement only: `tier1`, `tier2`, `hide` and `agent_overrides`. KBI has no per-tool permissions. | 0010 d18, 0023 d1 to d4 |
| `tiers.yaml` gains per-server `hide` lists (root's choice). KBI never hides tools by itself. | 0015 d8 |
| The `tier1` schema is now a list of `{server, tools}`, a breaking change. | 0012 d17 |
| `list_namespace_tools` applies the exec gate. | 0012 d18 |
| The README and the architecture overview state the purpose. `docs/agent-integration.md` explains KBI instructions. | 0019 d12 |
| Agent-gateway reads server summaries from installed manifests, which are world-readable under `/var/lib/kbi/packages/`. | 0042 d3, 0027 |

## 15. Listings

| Decision | Source |
|---|---|
| Manifests do not declare schemas. `tools:` is optional, with name, description and optional `sampling` and `elicitation` flags. `arguments:` is removed. | 0015 d1 |
| The kernel caches each server's last live listings (tools, prompts, resources and templates, all pages) in `/var/lib/kbi/kernel/listings/<server>.json`, updated on every live listing and on `list_changed`. | 0015 d2 |
| The cache is one JSON document per server, format version 1, written atomically by the driver. Cached listings are trusted until the server is next reached, then refetched. A corrupt file is ignored. An uninstalled server's cache is deleted. | 0034 d5 to d8 |
| Hidden tools and prompts are answered as unknown (-32602). Unknown and forbidden namespaces get the same result. A listing a server does not advertise is empty. Embedded resources carry `dev.kbi/originalUri` on the inner object. | 0033 d5 to d9 |
| After install, the kernel makes one control-session connection to fill the cache. Failure is logged. | 0015 d3, d9 |
| While a server is disconnected, its cache serves summaries, Tier 1 and promoted listings, and `list_namespace_tools`. Without a cache, the kernel connects lazily, connects Tier 1 and promoted servers at agent connect, and uses the manifest description for the summary. | 0015 d4 and d5 |
| Live tools are shown. Tools the approval does not name get no sampling or elicitation. Tools that appeared since install are reported for information only. | 0015 d6 and d7 |

## 16. kbi-apply

| Decision | Source |
|---|---|
| A root helper that is not an MCP server, has no network and is socket-activated. It is the only writer of derived outputs, including server accounts (`kbi-mcp-<name>`) and per-agent server templates. | 0002 d3, 0010 d1, 0020 d2, d13 |
| Requests arrive only over sockets, length-prefixed and bounded, and are identified by socket plus SO_PEERCRED. Replies are synchronous. There are no staging directories. | 0008 d10 and d11 |
| Framing: a 4-byte big-endian length, then at most 64 KiB of JSON. An empty or oversized message is rejected and the connection closed; a truncated one closes it. Every string and key is refused if it holds a control character, before the type is read. A shared crate, `kbi-apply-protocol`, holds framing, types and the client. | 0008 d2 as amended by 0030 d1 to d3 |
| Request types by socket: `units` takes `unit`, `per-agent-unit` and `profile`; `admin` takes `stage-package`, `install-package`, `apply-agent`, `remove-agent`, `uninstall-server` and `rerender`. | 0030 d4 |
| Peers: `admin` admits uid 0; `units` admits uid 0 or a member of `kbi-apply-units`, by primary or supplementary group, read with `SO_PEERGROUPS`. Without the group, `units` admits only root. | 0030 d5 |
| One request at a time across all connections. An idle connection is closed after 30 s; kbi-apply exits after 60 s without connections. | 0030 d6, d7 |
| Both sockets are read with `recvmsg`, one frame's bytes at a time, so a descriptor is attributed to its own frame. A package archive's descriptor travels as SCM_RIGHTS with the `stage-package` frame: exactly one, a regular file or pipe open for reading (not `O_PATH`); a descriptor on any other frame is closed and that request rejected. More than four descriptors with one frame is a protocol error that closes the connection. Staging holds the one-request lock, on a blocking thread; reading the archive times out after 30 s without data. | 0043 d8, d9, 0044 d15, d20 to d23 |
| The audit log (`/var/lib/kbi/audit/apply.log`, 0600 in 0700, append-only, `O_NOFOLLOW`) has one JSON line per request: time, channel, peer UID and PID, request, outcome and reasons, and the reply's result when it has one. While it cannot be written, every request is refused. | 0030 d8, d9, 0043 d14 |
| Sockets: `apply-units` (policy) and `apply-admin` (root CLI). The service declares `Sockets=` for both and dispatches by FD name. | 0009 d4, 0012 d12 |
| Typed unit requests, with the field set shown in 0008 d1. Parsing is strict: unknown fields rejected, 64 KiB limit, no control characters. Socket units, core-fs drop-ins and egress units each have their own typed request. | 0008 d1 to d3 |
| Bounds: lists 64, strings 4,096 bytes, credentials 32, entries 255 bytes; memory 16 MiB to 1 TiB, tasks 1 to 65,536, CPU 1 to 10,000 %, sessions 1 to 64. Reserved environment keys: `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `NOTIFY_SOCKET`, `CREDENTIALS_DIRECTORY`, `INVOCATION_ID`, `JOURNAL_STREAM`, `MAINPID`, systemd's `*_DIRECTORY` variables, and the prefixes `LD_`, `LISTEN_`, `SYSTEMD_`, `WATCHDOG_` and `KBI_`. Paths and entries are checked as text, segment by segment. | 0008 d1 as amended by 0032 d2 to d5 |
| Ring 0 is accepted only with a Ring 0 grant in the approval record. Shipped system servers remain static units. | 0008 d1 |
| Capabilities come from a closed, compiled-in set, within the approval, at Ring 0 and Ring 1. Ring 2 has none. | 0008 d1 as amended by 0028 d3 |
| `paths` must be absolute and normalized, bounded only by the approval or agent record. | 0008 d1 |
| Requests are checked against the compiled-in ring floor and the approval record (or the agent record, for core-fs), and rejected in full if they exceed either, never clamped. | 0008 d4 |
| The package digest must equal the approval's digest. | 0008 d5 |
| Ring, transport and package must equal the approval's; instancing must match the request type. Direct ranges lie within approved destinations by CIDR; ports and `resolver: system` must be approved; proxied hosts match `hosts` or `auth_hosts`, with private ones inside their approved range; paths equal or lie inside approved paths; limits, capabilities, sessions and home access stay within the approval. Host state is checked last: no symlink along a path, and the entry a regular file in the installed package. | 0008 d4 as amended by 0032 d8 to d14 |
| Profile requests: the ring equals the approval's; sampling and elicitation only where approved; per-tool limits within each tool's approval and profile limits within the largest; `max_concurrent` 1 to 16; `tool_use_policy` fixed to `own_only` and `never`. | 0032 d15 |
| Approval records are parsed strictly (unknown fields named), capped at 256 KiB, refused if symlinked, and must name the server their file is named for. | 0032 d16 |
| Templates are compiled in. The renderer emits directives from code, with per-directive encoders (`%%`, `$$`, quoting, path re-checks). `ExecStart` is the package entry or `kbi-shim` and never has a prefix. The directive allow-list is removed. | 0008 d6 to d9 |
| Encoders: command-line words, `Environment=` assignments and bind paths are always double-quoted, with `\` and `"` escaped and `%` as `%%`; `$` as `$$` on command lines only; `:` as `\:` in bind paths. Control characters are refused, never written. Template text may hold `%` only as `%i` or `%d`. Ranges are written in canonical form, sizes with a suffix when exact. | 0008 d8 as amended by 0029 d8 |
| A package `entry` contains no `\`, `"` or `'`, which systemd refuses in an executable path. | 0008 d1 as amended by 0029 d3 |
| Accepted requests and output hashes are stored in `/var/lib/kbi/apply/`. Writes are atomic with `O_NOFOLLOW`, then `daemon-reload`. A root-edited generated file is saved as `<file>.kbi-saved-<timestamp>` and regenerated. Only recorded paths are deleted. | 0008 d12 to d14 |
| Records are kept per request subject, `<state>/records/<kind>/<name>.json`, 0600 in 0700. Outputs are written only under `/etc/systemd/system`, `/etc/kbi/generated` and `/etc/kbi/sampling`, every target checked before any is written. A file kbi-apply never recorded is saved aside before being replaced, a symlink is replaced rather than followed, and an edited file is saved rather than deleted on removal. Saved names are `<file>.kbi-saved-<YYYYMMDDTHHMMSSZ>`. Unchanged files are not rewritten, and `daemon-reload` runs only when a file changed. | 0008 d12 to d14 as amended by 0031 d2 to d8 |
| Known limitation: a partly failed multi-file write leaves files out of the record, which the next apply saves aside. | 0031 d9 |
| `rerender` re-applies stored requests after an upgrade. A request that now fails leaves the old unit in place and is reported. New and stored requests take one path: a complete check (grammar, floor, current approval, host), rendering, verification, then writing. | 0008 d15, 0029 d11 |
| `systemd-analyze verify` runs before install, on the units staged in a private directory. A failing exit, or any output naming a rendered unit (errors and warnings alike), blocks it; output about other units on the host is ignored. CI runs golden-file, round-trip and fuzz tests on the renderer, and lints and verifies the golden units. | 0008 d16 and d17 as amended by 0029 d9 |
| A sampling profile is the checked request without its `type`, 0640 root:kbi-kernel. Without the `kbi-kernel` group, the request is refused. | 0010 d3, 0029 d10 |
| Root's drop-ins are never read, touched or reacted to. `kbi server show --effective` and `kbi doctor` display them for visibility only. | 0008 d18 and d19 |
| The unit sets `ProtectHome=no` and includes the home base directory (from `useradd` defaults) in `ReadWritePaths=`. | 0014 d14 |
| Default `ReadWritePaths=/etc /var/lib/kbi /home` (shadow-utils); with userdb, narrowed to `/etc/userdb /etc/systemd/system /etc/kbi /var/lib/kbi /home`. `apply.toml` records `[accounts] backend`, default `shadow`. | 0022 d6 |

## 17. Records, ownership and lifecycle

| Decision | Source |
|---|---|
| Single-writer rule: the root CLI writes admin inputs, kbi-apply writes derived outputs, and MCP servers write only their own StateDirectory. No directory has two writers. | 0010 d1 and d2 |
| The ownership table is in 0010 d3, with the core-fs drop-in row, 0016 d11 additions, and agent-gateway as the reader of `tiers.yaml` (0019 d11). It is kept machine-readable in `spec/`, and `kbi doctor` reports against it for information only. | 0010 d3 and d5 |
| `/etc/kbi/servers/` is removed. Secrets are 0600 root, delivered only through LoadCredential, and the kernel cannot read them. | 0010 d4 |
| The approval record holds the ring (optionally 0), network mode and destinations, paths, capabilities, sampling and elicitation scope, `package.version` and `package.digest`, `max_sessions`, `forward_roots`, `auth_hosts`, `instancing`, `home_access`, and the catalog fields `summary` and `skill_uri`, which the CLI fills from the registry's validation. Private destinations are `{host, port, range}` entries. | 0002 d6, 0010 d6, 0007 d23, 0016 d5, 0020 d12, 0021 d9, 0027 d2 |
| kbi-apply parses no package-supplied YAML: no manifest, and nothing else read from a package or quarantine. It does parse root-authored records, including YAML approval records. | 0010 d7, 0027 d1 |
| The kernel's catalog of installed servers is `/etc/kbi/generated/catalog.json` (0640 root:kbi-kernel), written by kbi-apply from approval records on every install, update and uninstall, with its entries checked. The kernel reads it at startup and on `server-changed`, checks it again (1 MiB cap, strict JSON, every entry, summaries sanitized), and keeps the catalog it has if the file is invalid. Notifications only trigger a re-read. | 0027 d3 to d6 |
| Packages are uncompressed POSIX tar only (magic `ustar\0`, version `00`; GNU and V7 headers rejected, naming `tar --format=pax`), passed as an FD over SCM_RIGHTS and digested while read. They are unpacked strictly into quarantine: regular files, directories and relative symlinks whose `..` components all come first and stay inside the package; `.` components dropped, `..` and control characters rejected; pax `path`, `linkpath` and `size` used, `mtime`, `atime`, `ctime`, `uid`, `gid`, `uname` and `gname` ignored, any other key rejected; a global header only with `comment` alone; timestamps ignored; parents created; a repeated path other than an existing directory rejected; a required end marker of two zero blocks, then only zeros; pax headers at most 8 KiB; mode and setuid normalization; limits of 1 GiB, 100,000 entries, 255-byte normalized paths and depth 32, and a 2 GiB stream; `openat` with `O_NOFOLLOW`. The tar reader is KBI's own (0040 d2). Quarantine entries are `quarantine/<hex>/`, unpacked first in a 0700 `.staging-*` directory. Install is an atomic rename to `packages/<name>/<hex>/`, named by the digest's hex part (a `:` would break systemd's bind syntax), when the approval names that digest. Quarantine directories are 0755 root, so staged packages are readable, by design. Units reference the digest directory, with no `current` link. | 0010 d7 to d11, 0021 d1, d3, 0029 d2, 0043 d1 to d7, d10, 0044 d1 to d9 |
| Quarantine expires after 24 h, by directory modification time, swept at every `stage-package` and, from Phase 4b, at boot; restaging resets the age. The value is read from `apply.toml` from Phase 4b section 9. Installing an installed digest is accepted; a digest not in quarantine is rejected. Packages have no output record: the packages directory is its own record, and removal deletes only `packages/<server>/<hex>/`, without following links or crossing mounts. | 0010 d10, 0043 d11 to d13 |
| Every installed server has a config file, `/etc/kbi/config/<server>/config`. The CLI writes it at install, empty when the package declares no keys, and every unit loads it with `LoadCredential=` and `KBI_CONFIG`. | 0010 d3 and d14 as amended by 0029 d1 |
| The registry validates manifests by reading quarantine directly by path, with no mount, and serves the read-only catalog (`search`, `get_manifest`, `list_installed`, skills). It no longer installs, updates or uninstalls. | 0010 d12, 0021 d2 |
| The root CLI may connect directly to system-server sockets for install steps. | 0010 d13 |
| Install flow: stage, then validate in the registry, then root approves (writing approval and config), then install the package, then policy builds requests that kbi-apply checks, renders, verifies and writes (units, generated files, profile, group, socket enable), then the kernel is notified and fills its listing cache. | 0010 d14, 0015 d3 |
| Every new digest needs approval. The CLI shows the privilege diff: one confirmation if nothing widens, otherwise each widened item is approved. | 0010 d15 |
| Uninstall flow: remove the server from agent records, then kbi-apply removes units, files, profile, group and packages, then the CLI archives the approval and config to `/etc/kbi/archive/<name>/<timestamp>/`, then the kernel and registry are notified. | 0010 d16 |
| Sampling changes edit the approval record. Policy resubmits, kbi-apply writes, the kernel reloads. On notification failure the kernel keeps the old profile and doctor reports it. | 0010 d17 |
| At install, the CLI passes the approved values from the approval record to policy, which cannot read it; policy builds requests within them. | 0042 d2 |

## 18. Unit and sandbox rules

| Decision | Source |
|---|---|
| Ring floors are compiled into kbi-apply. Every non-root server identity requires `ProtectSystem=strict`, `PrivateTmp=yes`, `RemoveIPC=yes`, `NoNewPrivileges=yes` and `RestrictSUIDSGID=yes`, plus `ProtectHome=yes` (shared; `tmpfs` when a path grant lies beneath `/home`, `/root` or `/run/user`) or `ProtectHome=tmpfs` (per-agent). Ring 2 adds: no network, empty capability set, strict syscall filter, `home_access` at most `read-only`. Ring 1 adds a syscall filter. Identity is the server's own account or the agent's account, not DynamicUser. | 0002 d5 as amended by 0008 d7, 0020 d6 and 0028 d2; Revision 2 section 3.5 |
| Path grants are rendered as `BindPaths=` and `BindReadOnlyPaths=`. A directory the template would make inaccessible, with a grant at or beneath it, is hidden with an empty read-only tmpfs instead: `ProtectHome=tmpfs`, and at Ring 2 `TemporaryFileSystem=<directory>:ro` in place of its `InaccessiblePaths=` entry. | 0028 d1, d2 |
| Proxied units use `RuntimeDirectory=kbi-mcp-<name>`, with the egress socket bound inside it; a per-agent instance uses `kbi-mcp-<name>@%i`, its own. Egress sockets are `SocketMode=0666` inside a 0700 directory. | 0012 d1 as amended by 0029 d6 |
| The Ring 0 package template has the identity floor and the network block, and no syscall filter. | 0029 d4 |
| Syscall filters: Rings 1 and 2 allow `@system-service`; Ring 1 denies `@mount @reboot @swap @raw-io @clock @cpu-emulation @debug @obsolete @privileged`; Ring 2 denies those and `@resources`. The set of additional syscall groups a request may name is empty. | 0029 d5 |
| Per-agent template pairs `kbi-mcp-<name>@.{socket,service}`: state in `kbi/per-agent/<name>/%i` with `StateDirectoryMode=0700`. | 0020 d13, 0029 d6 |
| Fixed template values: `MemoryHigh=` three quarters of the limit; `RestartSec=` 3 (Rings 0, 1) or 5 (Ring 2); at Ring 2, `StartLimitIntervalSec=60`, `StartLimitBurst=3` and `LimitNOFILE=256`; `PrivateDevices=` and `PrivateMounts=` at every ring; `IPAddressAllow=` never empty; units 0644. | 0029 d7 |
| No `BindPaths=` with DynamicUser. This now applies only to the egress units, the remaining DynamicUser units. | 0012 d2, 0020 d7 |
| Start-limit settings go in `[Unit]`. | 0012 d3 |
| `SystemCallErrorNumber=EPERM` everywhere. Ring 2 `TasksMax` defaults to 64. No tmpfs over `/etc` at Ring 2. Ring 2 is tested with Node and Python. | 0012 d4 to d7 |
| Core-fs has `KBI_ROLE=agent-fs`, not `KBI_RING=0`. | 0012 d16 |
| CI verifies units against an installed tree or with stub executables. | 0012 d20 |
| Verified on Debian 13 with systemd 257: two sockets through `Sockets=`; socket binds into `RuntimeDirectory=` for static and dynamic users, and the egress directory is unreachable without the bind; `ProtectHome=tmpfs` with a home bind; `User=%i` templates; instance-specific overrides; Ring 2 mounts; `StateDirectory=` ownership adjusted recursively when a unit's static account changes. `scripts/spikes/systemd-behaviour.sh` is run again per target distribution. | 0022 d1 to d3 |
| Fedora is not a target distribution: no spike or live runs there, and no Fedora-specific instructions in KBI's documents. The userdb back end is verified on a Debian host with `systemd-userdbd` installed. | 0041 d1 to d3 |
| Configuration and secrets come through LoadCredential. | Revision 2 conventions, 0010 d4 |
| Server units are not ordered after the kernel. | Revision 2 conventions |
| The kernel unit has `SupplementaryGroups=kbi-kernel` (primary group `kbi-system`) and both sockets in `Sockets=`, the control socket being its own unit, `kbi-kernel-control.socket`. `kbi-apply-boot.service`, a oneshot ordered before the kernel, applies agent records at boot. Generated units say "GENERATED BY kbi-apply". | 0042 d1, d12, d16 |

## 19. Network

| Decision | Source |
|---|---|
| Server network modes are `none`, `direct` and `proxied`. Direct mode is Ring 1 and above. Proxied mode uses a private namespace plus kbi-egress. | 0005 d6 |
| kbi-egress is CONNECT-only with no TLS interception, one instance per server, and does its own DNS. It refuses the address table in 0012 d14 unless the approval (or agent record) names the destination. IPv4-mapped addresses are normalized, and the unit `IPAddressDeny` mirrors the table. | 0005 d7, 0012 d14 and d15, 0016 d3 |
| Private destinations are approved with an address range (`{host, port, range}`). The CLI resolves the host and proposes the single address, and root may widen it. kbi-apply renders `IPAddressAllow=` for the range in a drop-in for the egress instance. The proxy requires the resolved address to fall within the range, refuses otherwise with an error, and audits it. Doctor reports drift. Public hosts are unchanged. | 0021 d9 to d12 |
| The sampling server's network comes from `kbi sampling configure <provider> [--endpoint]`. This writes `/etc/kbi/approvals/sampling.yaml` (proxied hosts for HTTPS APIs, or direct loopback for local model servers) and the credential. Known providers are pre-filled. kbi-apply renders `kbi-egress@sampling` and the drop-in `kbi-sampling.service.d/50-kbi-network.conf`. With no provider configured there is no network. | 0021 d4 to d8 |
| The shim runs a loopback relay and sets proxy environment variables. Clients that ignore them have no network. | 0005 d8 |
| systemd-resolved is a platform requirement: active, with its stub on `127.0.0.53` and `/etc/resolv.conf` served by the stub. Platform install and `kbi doctor` check it. kbi-egress queries the stub directly; its unit's only DNS allowance is `IPAddressAllow=127.0.0.53/32`. | 0024 d1 to d3 |
| Direct mode has `resolver: system or none` (default `none`). It controls only whether a direct-mode server may use DNS: `system` adds `IPAddressAllow=127.0.0.53/32`; `none` means literal addresses. Loopback is an ordinary range. | 0012 d8 and d9, 0024 d4 |
| Proxied mode is HTTPS only. A plain `http://` remote endpoint uses direct mode, and the install review flags it as unencrypted. | 0016 d9 and d10 |
| Agent network modes are `none`, `proxied {hosts}` and `full`. Defaults are `full` for adopted accounts and `none` for created accounts. Changed with `kbi agent network`. | 0016 d1 and d2 |
| Proxied agents use `kbi-agent-egress@<user>`, configured from the agent record. Core-fs runs a loopback relay and sets `HTTPS_PROXY`, `HTTP_PROXY` and `NO_PROXY` for commands. | 0016 d3 |
| A root agent's core-fs has no network mode. | 0016 d4 |
| OAuth consent is a root CLI action only. `kbi server auth` performs discovery and records `auth_hosts`. The egress allow-list is `hosts` plus `auth_hosts`. | 0005 d10, 0016 d5 and d6 |
| The shim stores rotated tokens in its StateDirectory, keyed by a hash of the seed credential. A new seed discards the stored token. | 0016 d7 and d8 |
| The postgres example uses `localhost`, resolved through `/etc/hosts`, so it needs no `resolver: system`. | 0042 d10 |

## 20. Core-fs

| Decision | Source |
|---|---|
| One instance per agent, running as that agent's account, socket-activated, created and removed by kbi-apply. | 0003 d1, 0011 d11 |
| Sandbox: `ProtectSystem=strict`, PrivateTmp and PrivateDevices, NoNewPrivileges, empty capability set, syscall filter. Commands run in the instance's cgroup. Limits are per agent. | 0003 d2 and d3 |
| Home directory resolved through NSS and rendered into the drop-in. `ProtectHome=tmpfs` plus `BindPaths=<home>`. Extra paths come from the record. | 0014 d10 and d11 |
| A root agent's instance comes from a separate template with no sandbox. | 0014 d12 |
| Read tools for every agent. `write_file` and `execute_command` require exec, checked at listing, at calls and in `list_namespace_tools`. | 0003 d5, 0010 d18, 0012 d18 |
| Revoking exec terminates running commands and fails pending writes. | 0009 d12 |
| The core-fs template omits `Group=`, so the account's primary group applies. Path grants are binds (now the rule for every server unit, 0028 d1). The root agent's core-fs is an instance-specific unit, `kbi-core-fs@root.service`, rendered by kbi-apply. In proxied mode the drop-in has `Requires=` and `After=` on `kbi-agent-egress@<user>.socket`. | 0042 d4 to d6, d15 |

## 21. Configuration files

| Decision | Source |
|---|---|
| kernel.toml gains `max_sessions_per_server`, `max_sessions_per_server_ring2`, `serialized_queue_timeout_secs`, `max_wire_name`, `max_message_bytes` and the writer queue size. | 0007 d23, 0013 d8, 0017 d2 |
| kernel.toml loses `socket_pattern`, `tool_name_max`, `tool_collision`, `[security]`, `[tasks]`, `dbus_address` and `pid_file`. | 0011 d2, 0013 d11, 0018 d12 |
| Every file path comes from config. Unknown keys produce a warning, and `kbi doctor` reports them. | 0018 d12 and d13 |
| apply.toml loses `[staging]`, `account_requests` and the UID range. | 0008 d10, 0009, 0011 |
| `kernel.toml` has `policy_cache_ttl_secs` in `[permissions]`, and no `[security]`, `[boot]`, `[per_agent]` or `[systemd]` tables. Listing caps, the summary length and the downstream-instructions cap are compiled in. `apply.toml` has `[accounts] backend` (default `shadow`) and `home_base`, set by platform install. | 0042 d7, d8, d11 |

## 22. CLI

| Decision | Source |
|---|---|
| Agent commands: `kbi agent add`, `remove [--purge]`, `grant`, `revoke`, `grant-exec`, `revoke-exec`, `allow-path`, `deny-path`, `network`, `refresh`. | 0009 d3 and d12, 0011 d9, 0016 d2 |
| Server and platform commands: `kbi connect`, `kbi server reset`, `kbi server show --effective`, `kbi doctor`, `kbi update`, `kbi server auth` (with discovery). | 0014 d1, 0017 d11, 0008 d19, 0010 d5 and d15, 0016 d5 |
| `kbi server start`, `stop` and `restart` invoke `systemctl` as root. | 0012 d13 |
| `kbi uninstall <server> [--purge]` keeps the server's state unless `--purge` is given. `kbi sampling configure <provider> [--endpoint <url>]` writes the sampling approval. | 0020 d10, 0021 d4 |
| Admin operations never go through `kernel.sock`. | 0009 d11, 0010 d13 |
| `kbi tier hide` and `kbi tier unhide` edit the `hide` lists; the CLI is the writer of `tiers.yaml`. | 0042 d9 |

## 23. Implementation phases (approved for Revision 3)

0 Groundwork. 1 Kernel core (complete). 2 First end-to-end path. 3 Identity and permissions. 4 kbi-apply (including server accounts). 5 Per-agent core-fs. 6 Agent-gateway. 7 Policy, registry and install flow. 8 Transports and egress. 9 Per-agent packages (ADR-0020). 10 Notifications (merged). 11 Sampling and elicitation. 12 Operations tooling. 13 Tasks (deferred). 14 Hardening. The CLI grows within each phase. Phase content is as in architecture.md section 15.

| Decision | Source |
|---|---|
| Phase numbers are kept; merged phases keep their number with a pointer. | 0025 d1 |
| Phase 2 keeps its live-host milestone (verification in a VM, not use). It also takes MCP logging. | 0025 d2 |
| Phase 3 is periodic re-resolution and revocation in the router. The control socket, `kbi agent refresh`, installed packages in the catalog, and platform install (`kbi platform install` with its requirement checks) are in Phase 4. | 0025 d3, d4 |
| Phase 6 is the agent-gateway server and the kernel's profile request. The router holds `initialize` until the profile arrives, with a timeout and the fallback. | 0025 d5 |
| Phase 10 is merged: logging into Phase 2, relayed cancellation into Phase 11. Phase 11 also advertises client capabilities per session. | 0025 d6, d7 |
| Each phase starts with a plan document in `docs/plans/`, drawn from this register. | 0025 d9 |
| Control sessions (ADR-0015 d9) are built in Phase 7, with the install-time listing-cache fill that first needs them. | 0034 d17 |
| Phase 4 is split into 4a (protocol, outputs, rendering, packages) and 4b (accounts and integration), each with its own log. 4a's root-only checks run with 4b's in `scripts/live/phase4.py`. | 0040 d1, 0043 d15 |
| Fuzzing in Phase 4 is hostile fixtures in CI; coverage-guided fuzzing is Phase 14. | 0040 d3 |
| Per-agent template rendering is in Phase 4. Phase 9 keeps instances from agent records, home drop-ins, root-agent instances and kernel routing. | 0029 d14 |
| Enabling server sockets at install and restarting on update are planned with the install flow in Phase 7. | 0029 d13 |
| `shim.toml`, the HTTP request fields and `http-local` units are in Phase 8; `stdio` and `http-remote` units are rendered from Phase 4. | 0029 d12 |
| `units/templates/` is removed with policy's `unit_gen.rs` in Phase 7. | 0029 d15 |

## 24. Open items carried forward

| Item | Source |
|---|---|
| Enforcing sampling confirmation (the `confirmation` block). Until this is decided, the field cannot ship, under the enforcement-test rule. | 0007 open items, 0018 d10 |
| Whether budgets persist across kernel restarts. | 0007 |
| Whether an agent's identity is ever disclosed to a server. | 0007 |
| Opt-in `instancing: per-session` (Accept=yes), particularly for Ring 2. | 0007 alternatives |
| Several single-flight sessions per agent for servers that cannot correlate. | 0007 alternatives |
| Read-only self-view meta-tools. | 0009 d11 |
| A non-root admin role. | 0009 |
| Transient units instead of unit files (deferred). | 0002, 0008 |
| Separate gates for `write_file` and `execute_command`. | Package 1 open items |
| Content inspection of sampling. | 0018 d9 |
| Package provenance and signatures. | 0010 |
| MCP tasks. | 0018 d3 |
| A subscribable resource for KBI instructions. | 0019 alternatives |
| Supporting more than one MCP revision. | 0018 d15 |

## 25. Superseded or rejected: do not carry forward

- One connection per server, accepting one connection at a time (0001 d2); Accept=yes as the default.
- The manifest snapshot as the pre-connection listing (0001 d5), `arguments:` in manifests, and registry listing snapshots for the kernel.
- Eager Ring 0 boot, boot failing when any system server fails, the `[boot]` server list, and the control sessions opened at boot.
- `DynamicUser=yes` for installed servers and system servers, DynamicUser as a ring-floor element, and `/var/lib/private` state for servers (ADR-0020).
- Quarantine at 0700 with a read-only mount for the registry (ADR-0021).
- Per-agent instancing as shipped-only or tied to Ring 0 (ADR-0020).
- Userdb as the preferred account back end, and nss-systemd alone as the detection rule (ADR-0022).
- A minimum wire budget of 32 (ADR-0022).
- `kbi server reset` as `reset-failed` alone; control sessions for Ring 0 listings; `dev.kbi/originalName` on every name; the `--run-dir` and `KBI_RUN_DIR` development flags (ADR-0026).
- Phase 3 holding the kernel control socket; Phase 10 as a separate phase (ADR-0025).
- kbi-apply parsing no YAML at all; the kernel learning installed servers by parsing manifests (ADR-0027).
- Capabilities for Ring 1 only, read literally so that Ring 0 gets none; `ProtectHome=yes` for a shared server whose path grant lies beneath `/home`; `ReadWritePaths=` and `ReadOnlyPaths=` for path grants (ADR-0028).
- One stored record per server, and `daemon-reload` after every write (ADR-0031). Accepting a lower ring or another transport than the approval names (ADR-0032).
- A config file only for packages that declare keys; package directories named with the `sha256:` prefix; one runtime directory shared by every per-agent instance; per-agent template rendering in Phase 9; any `systemd-analyze verify` output at install, including other units', blocking the install (ADR-0029).
- systemd-resolved as optional, and "without resolved, direct-mode servers use literal addresses" as the fallback (ADR-0024).
- A verification run on Fedora (ADR-0022, "Verification needed") (ADR-0041).
- Quarantine entries named by the full digest, `quarantine/<digest>/`; quarantine expiry without a stated trigger; audit records without the reply's result; separate live checks for Phase 4a (ADR-0043).
- Symlinks accepted whenever each target, resolved lexically on its own, stays inside the package: a later link can make an earlier one climb out (ADR-0044).
- `tier1_gated` in `tiers.yaml`, in either its Revision 2 form (`requires_group`) or as extra exec gates. An existing key produces a warning and is ignored (ADR-0023).
- The polkit rule and any kernel unit control (0002 d2).
- Staging directories, the directive allow-list, and policy rendering unit text (0002 d4 and d5).
- `kbi-apply-accounts`; agent-gateway account tools (`create_agent`, `set_agent_permissions`, `disconnect_agent`) and `user_mgmt.rs`.
- `agent-<name>` users, a KBI agent UID range, the fixed `nologin` shell and the fixed home rule, `/var/lib/kbi/agents/`.
- A fixed group shape, UID range checks at connect, tainting, reconciliation timers, and refusing foreign drop-ins or edited files.
- "Ring 0 never installable".
- `/run/kbi/servers/` as the shared directory for system and per-agent sockets, and `socket_pattern`.
- Tool-name exclusion, the 42-character tool limit, `tool_name_max`, `tool_collision`, and percent-encoded resource URIs.
- `/` as the default separator, and hardcoded `/` splitting in sampling code.
- `/etc/kbi/servers/` (config, shim and egress files together), and a kernel able to read secrets.
- Registry `install`, `uninstall` and `update` tools; the copy and delete code in `repository.rs`.
- The `Arc<Mutex<Kernel>>` state model, and tearing down a connection on a malformed line.
- `heuristic_inspection`, and the `_meta.kbi.confirmation_required` hint as an enforcement mechanism.
- Core-fs network grants as `PrivateNetwork=no` plus `IPAddressAllow`, and the network denied by default for every agent.
- `TemporaryFileSystem=/etc` at Ring 2, `BindPaths=` with DynamicUser, `StartLimitIntervalSec` in `[Service]`, kill-on-syscall-filter, `TasksMax=16`.
- `KBI_RING=0` on core-fs, and `CAP_NET_BIND_SERVICE` in the postgres example.
- An undocumented same-UID access path. It is now documented, not removed.
- "System prompt" as an undefined, kernel-side or pass-through concept.

---

## 26. Details Revision 3 fills in without an ADR (for review)

These are implementation-level details needed to write consistent units and examples. None changes an ADR decision.

Items 1 to 33 predate the rule, set during Phase 4, that every decision made while implementing is recorded as an ADR (docs/plans/README.md). From Phase 4 on, implementation decisions are in ADRs (ADR-0029 to ADR-0032 for Phase 4a sections 1 to 4), not in this section. The phase-implementation items below are also recorded as ADRs: items 17 to 22 and 27 in ADR-0033, items 23 to 26 in ADR-0034, item 28 in ADR-0036, items 30 and 31 in ADR-0037, items 29 and 32 in ADR-0038, and item 33 in ADR-0039. Items 1 to 16, written when Revision 3 was assembled, are recorded in ADR-0042, where decision N is item N. Where an item and its ADR differ, the ADR is right.

1. The kernel unit adds `SupplementaryGroups=kbi-kernel`, so the kernel can read sampling profiles (0640 root:kbi-kernel) while its primary group stays `kbi-system`. The kernel control socket is its own socket unit (`kbi-kernel-control.socket`), and the kernel service lists both sockets in `Sockets=`.
2. During install step 5, the CLI passes the approved values from the approval record to policy, because approval records are 0600 root and policy cannot read them. Policy builds requests within those values.
3. Agent-gateway reads server summaries from the installed package's manifest, which is world-readable under `/var/lib/kbi/packages/`.
4. Core-fs path grants are rendered as `BindPaths=` and `BindReadOnlyPaths=` rather than `ReadWritePaths=` and `ReadOnlyPaths=`. Grants under directories hidden by `ProtectHome=tmpfs` are visible only through a bind.
5. The core-fs template omits `Group=`, so the account's own primary group applies. This matters for adopted accounts.
6. The root agent's core-fs is an instance-specific unit file, `kbi-core-fs@root.service`, rendered by kbi-apply. It takes precedence over the template for that instance.
7. `policy_cache_ttl_secs` moves from the removed `[security]` table to a `[permissions]` table. The `[boot]`, `[per_agent]` and `[systemd]` tables are removed, because boot lists, per-agent servers and unit names are now fixed by the platform.
8. Listing caps, the summary length and the downstream-instructions cap stay compiled-in defaults, not kernel.toml keys, since no ADR made them configurable.
9. `kbi tier hide` and `kbi tier unhide` CLI commands for the `hide` lists, since the CLI is the writer of `tiers.yaml`.
10. The postgres example uses `localhost`, which resolves through `/etc/hosts` with no DNS, so it needs no `resolver: system`.
11. apply.toml gains `[accounts] backend = "shadow" | "userdb"` (default `shadow`, ADR-0022 d6) and `home_base`, both set by platform install.
12. A oneshot unit, `kbi-apply-boot.service`, ordered before the kernel, implements "kbi-apply applies agent records at boot" (ADR-0009 d7). kbi-apply itself is socket-activated and would not otherwise run at boot.
13. Following ADR-0018 d10, the `confirmation` block is removed from the manifest and profile schemas until the open item in ADR-0007 is decided, because no field may ship without an enforcement test.
14. System-server tool sets are reduced to match the decisions:
    - policy keeps `build_requests` (root CLI only) and `show_policy` (read-only);
    - registry keeps `validate_package`, `search`, `get_manifest`, `list_installed`, and `forget` (root CLI only, on uninstall);
    - agent-gateway exposes no tools beyond the profile request the kernel makes, and `group_resolve.rs` is dropped, since the kernel supplies permitted servers.
15. In proxied mode, the core-fs drop-in also carries `Requires=` and `After=` on `kbi-agent-egress@<user>.socket`, mirroring the server units.
16. Unit comments say "GENERATED BY kbi-apply", replacing "GENERATED BY kbi-policy, APPLIED BY kbi-apply".

Filled in while implementing Phases 1 and 2. They shape later phases but change no decision:

17. **Hidden tools and prompts** are answered as unknown (-32602). The denial is audited with its reason.
18. **Meta-tool errors.** An unknown or forbidden namespace is an `isError` result, worded identically in both cases. An unreachable server is the same -32603 error a `tools/call` gets.
19. **Namespaces.** An agent's namespaces are its permitted servers with no Tier 1 placement. `list_namespace_tools` with a namespace works for any permitted server.
20. **Listings:**
    - a listing whose capability a server does not advertise is empty and is not requested;
    - an empty `nextCursor` ends a listing.
21. **Embedded resources** carry `dev.kbi/originalUri` on the inner `resource` object, next to the URI it describes.
22. **Accounts:**
    - a peer UID with no passwd entry has no username and no groups, so it cannot use core-fs;
    - a failed group lookup refuses the connection rather than granting nothing silently.
23. **Session lifecycle:**
    - a cancelled request does not keep a session from idling, because the server owes it no reply;
    - per-agent servers are not capped;
    - backoff is per (account, server). While cooling, requests fail at once with the last reason;
    - a ready session that ends, and a wait for a slot that times out, do not cool down;
    - the cap of a shared server comes from its catalog entry: the approval's `max_sessions`, or its ring's default.
24. **Listing cache:**
    - one JSON document per server, format version 1, written atomically and in order;
    - a cached listing is trusted until the server is next reached, then refetched;
    - an uninstalled server's cache is deleted;
    - mapping issues are audited when listings are fetched live, not when the cache is loaded.
25. **Logging:**
    - a connection that never set a level receives no server log messages;
    - each session is sent the most verbose level of its account's connections, and only if its server advertises `logging`;
    - every server log message is journaled under target `kbi::server`.
26. **Failure diagnosis** runs on connect failures. It uses systemd's `LoadUnit`, which needs no privilege, and gives up after 2 seconds. A server that dies before finishing `initialize` is reported as a closed session; its socket's failure is diagnosed on the next attempt.
27. **Server cancellations:** `notifications/cancelled` from a server is dropped and audited until servers can send requests to the kernel (Phase 11).

Filled in while implementing Phase 3 (docs/plans/phase-3-plan.md, decisions log):

28. **Re-resolution** is per account (UID), with one refresh timer running while any agent is connected. An account is looked up once per cycle, never twice at a time, and every resolved connection of the account gets the result. Phase 4's control socket and `kbi agent refresh` use the same `RefreshPermissions` path for one account at once.
29. **Every account lookup has a 10-second timeout** in the driver, a compiled-in constant. At connect, a failed or timed-out lookup refuses the connection. On a refresh, it keeps the current permissions, writes a `permissions-lookup-failed` audit record, and is retried on the next cycle.
30. **Applying a change:**
    - lost servers' sessions are closed, and their requests fail with -32003 "access to server X was revoked";
    - revoked exec cancels the account's exec-gated calls, which are marked when routed: `notifications/cancelled` to core-fs, and -32003 "exec was revoked" to the agent. Core-fs terminates a cancelled command (Phase 5);
    - a renamed account's per-agent sessions are closed with -32603 "the account was renamed";
    - any change sends `tools`, `prompts` and `resources` `list_changed` to initialized connections and writes `permissions-changed`. An identical set does neither.
31. **A waiting `list_namespace_tools`** is checked against current permissions when its listing arrives, so a namespace revoked meanwhile is not revealed.
32. **Removal.** An account that had a username and now has no passwd entry is removed: one `agent-removed` record, every connection of the UID closed, its sessions ended.
33. **`kbi connect` exits when either side closes, even with its stdin still open.** The CLI runs on a runtime shut down in the background, because Tokio's stdin reader holds a blocking thread that a normal runtime drop waits for.

## 27. Inconsistencies noticed while compiling (resolved)

All four were decided after review:

1. **The registry cannot read quarantine as specified.** Resolved by ADR-0021 d1 to d3: quarantine is 0755, and the registry reads it directly.
2. **The sampling server's egress allow-list has no source.** Resolved by ADR-0021 d4 to d8: a sampling approval record written by `kbi sampling configure`, rendered by kbi-apply.
3. **Unit-level egress deny versus approved private destinations.** Resolved by ADR-0021 d9 to d12: private destinations carry an approved range, rendered as `IPAddressAllow=` and checked by the proxy.
4. **Per-agent instancing for packages.** Resolved by ADR-0020: a root-approved instancing option, independent of rings, with static service accounts for shared servers.
