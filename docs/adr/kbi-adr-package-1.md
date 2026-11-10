# KBI Architecture Decision Records, Package 1

Date: 2026-10-08
Status of all records: Proposed
Amends: KBI Architectural Plan (docs/architecture.md) and README

## Provenance and scope

These records are derived only from the architecture plan and README supplied in the originating conversation and from the review of them that followed. Anything not stated in those sources is a proposal and is labeled as such. Claims about systemd, polkit, and client behavior come from the reviewer's knowledge and are listed under "Verification needed" in the relevant record; confirm them against the target systemd version (250 or later) before implementing.

The records address five review findings: the socket and service model (ADR-0001), invalid directives and kernel privilege (ADR-0002), per-agent filesystem authority (ADR-0003), tool naming (ADR-0004), and transport coverage (ADR-0005). ADR-0006 records the resulting component and documentation changes. The final section lists review findings and open questions that remain unresolved.

Index:

- ADR-0001: Server socket and service model
- ADR-0002: Unit validation, scoped kernel privileges, and the kbi-apply helper
- ADR-0003: Per-agent core-fs instances and gated Tier 1 tools
- ADR-0004: Wire format for namespaced names
- ADR-0005: Transport adapters and the egress proxy
- ADR-0006: Component inventory, boot sequence, and documentation amendments

---

## ADR-0001: Server socket and service model

Status: Proposed
Superseded in part by: ADR-0007 (d2, d6, d7); ADR-0015 (d5)
Supersedes: Sections 3.3 to 3.5 (socket and stdio wiring), part of Section 10 (eager connection)

### Context

The generated and shipped service units combine socket activation with Accept=no and bind the service's standard input and output to the socket. For a non-accepting socket unit, systemd passes the service the listening socket rather than an accepted connection. A server reading and writing stdio on those descriptors therefore cannot exchange messages with the kernel as the plan intends.

The documents also leave open when the kernel connects to installed servers. Building a per-agent aggregated tool list requires tools/list from every permitted server, which implies activating all of them when an agent connects. That defeats the stated goal of on-demand startup.

### Decision

1. Sockets keep Accept=no. Services do not bind stdin or stdout to the socket; stdin is null and stdout and stderr go to the journal.
2. Each server receives its listening descriptor, named "mcp", through the standard sd_listen_fds protocol (LISTEN_FDS and LISTEN_FDNAMES). It accepts one connection at a time. Socket mode 0660 with group kbi-system means the kernel is the only possible peer.
3. Framing on the connection is newline-delimited JSON-RPC, identical to MCP's stdio framing, so native servers and the shim from ADR-0005 share one codec.
4. Ring 0 servers are connected eagerly at boot, as in the current boot sequence. All other servers are connected lazily, on the first routed request that needs them.
5. Until a server's first connection, aggregated listings (tools, prompts, resources) come from a snapshot of the manifest taken at install time. On first connection the kernel refreshes from the live server, updates the routing table, and fans out list_changed to permitted agents if the live data differs from the snapshot.
6. On connection loss the kernel fails every in-flight request for that server with a JSON-RPC error to the originating agent, discards ID mappings, pending sampling and elicitation relays, and marks active tasks failed. Agent subscriptions stay in the reference-count table and are re-issued after reconnection. Reconnection uses exponential backoff (proposal: 1 second doubling to a 30 second cap) and repeats the initialize handshake and a listing refresh.
7. Idle release (proposal): when a lazily connected server has had no in-flight requests, active tasks, or subscriptions for an idle timeout (proposal: 300 seconds), the kernel closes the connection. The server exits on end-of-file and systemd reactivates it on the next connection.

### Consequences

- Servers must implement the sd_listen_fds contract or run behind the shim (ADR-0005).
- Unit templates for all rings change as described; BindsTo on the socket unit is retained.
- Cold-start latency appears on the first request after idle. The manifest snapshot keeps agent connection fast.
- The kernel needs a per-server connection state machine (disconnected, connecting, ready, draining).

### Alternatives considered

- Accept=yes with template units: rejected. Only one peer ever connects, and per-connection instances complicate shared server state, unit naming, and cgroup accounting.
- Kernel spawns and supervises server processes: rejected; it contradicts the principle of delegating process management to systemd.
- Eager connection to all servers: rejected; it defeats on-demand startup and slows agent connection.

### Verification needed

Confirm the listening-socket behavior for non-accepting socket units in systemd.socket(5) and systemd.exec(5) on the target version. If the behavior differs from the review's reading, the lazy-connection and idle-release decisions still stand, but the rationale in Context changes.

---

## ADR-0002: Unit validation, scoped kernel privileges, and the kbi-apply helper

Status: Proposed
Superseded in part by: ADR-0008 (d4, d5); ADR-0009 (d3, d5); ADR-0020 (d5)
Amended by: ADR-0008 (d3); ADR-0010 (d6); ADR-0012 (d1, d2)
Supersedes: Sections 3.2 and 3.3 (kernel and policy unit privileges), the unit-writing responsibilities of the policy server and group and user management in agent-gateway

### Context

Three problems share one root cause.

First, the shipped kernel unit uses BusPolicy, which is not a systemd directive, and RestrictSUIDs, which should be RestrictSUIDSGID. Systemd warns on unknown directives and ignores them, so the intended hardening is silently absent.

Second, the policy server holds capabilities that permit writing arbitrary files and has write access to the systemd unit directory. Anything that can author a unit can author one that runs as root, so a compromise of that Ring 0 server is a compromise of the host. Agent-gateway wraps useradd, usermod, and gpasswd, which carries the same property for user and group management.

Third, the kernel's D-Bus access, as described, can start and stop any unit.

### Decision

1. Replace BusPolicy and RestrictSUIDs with valid directives. CI runs systemd-analyze verify on every shipped unit and on units generated from templates against fixture manifests, and fails on any warning.
2. Scope the kernel's systemd authority with a polkit rule. The kernel account may start, stop, restart, and query status only for units under the kbi-mcp- prefix and the per-agent core-fs instances from ADR-0003. The kernel no longer reloads the daemon, enables or disables units, or writes units.
3. Introduce kbi-apply, a small root-owned helper that is not an MCP server, has no network access, and is socket-activated. It exposes a closed set of verbs for host mutation: install and remove server units, create and remove agent users, change group membership, and write per-agent core-fs drop-ins. This deliberately extends the earlier description, which only moved unit installation, because the same privilege concern applies to user and group changes.
4. The policy server and agent-gateway run without capabilities and without write access to systemd or account databases. They write proposed changes into a staging directory. Kbi-apply reads staged requests, validates them, applies them, reloads systemd, and appends an audit record.
5. Kbi-apply validation includes: a closed allow-list of directives for generated units; per-ring floors (for example, Ring 2 must have no network, an empty capability set, NoNewPrivileges, and the strict syscall filter); ExecStart must resolve inside the server's package directory; unit names must match the fixed prefix and the server name pattern from ADR-0004; no drop-ins other than those it generates itself; writable paths limited to the state directory plus paths recorded in the approval record; agent UIDs within a reserved range, shell fixed to nologin, home directory fixed; group names limited to the kbi-server- prefix and the kbi-exec group.
6. Approval records are root-owned files written only by the kbi CLI under admin authority at install time. They capture what the admin approved: ring, network mode and destinations, extra paths, capabilities, and sampling scope. Kbi-apply refuses any request that exceeds its approval record, so a compromised policy server cannot widen privileges.

### Consequences

- The trusted computing base moves to kbi-apply and to the root-run CLI. Kbi-apply must stay small, avoid JSON-RPC and network code, and be fuzzed and audited separately from the rest of the platform.
- The install flow gains a hop: registry, policy, staging, kbi-apply. The command to refresh policy regenerates the staged units and reapplies them.
- A bug in the policy server can now produce only units that pass the validator, bounded by the approval record.
- Ring 0 servers lose capabilities that the original plan granted them.

### Alternatives considered

- Keep the policy server privileged and harden it in place: rejected; the ability to author units is itself root-equivalent.
- Use transient units via the systemd manager instead of unit files: attractive because nothing is written to disk, but transient units do not survive reboot, would need regeneration at boot, and are harder to inspect. Deferred, not rejected.
- Polkit scoping alone with no helper: insufficient, since it covers manager operations but not file writes, user creation, or group management.

### Verification needed

Confirm that a polkit rule can match on unit name for the manage-units action on the target distribution, and which directives systemd-analyze verify reports for unknown names.

---

## ADR-0003: Per-agent core-fs instances and gated Tier 1 tools

Status: Proposed
Superseded in part by: ADR-0016 (d4)
Amended by: ADR-0007 (d6); ADR-0009 (d3); ADR-0011 (d1); ADR-0014 (d1, d2); ADR-0017 (d7); ADR-0020 (d6)
Supersedes: core-fs as a single Ring 0 DynamicUser service; Tier 1 default listing (Section 7); step 9 of the boot sequence

### Context

Core-fs is Tier 1, so every agent sees execute_command and write_file. As a single DynamicUser service, it cannot enforce per-agent filesystem boundaries, because every call runs under one service identity. This bypasses the group-based access model: an agent with no server groups still has shell-level authority through core-fs. The plan's sandboxing module for per-agent boundaries has no mechanism to rely on.

### Decision

1. Core-fs becomes a per-agent template: a socket and service pair instantiated for each agent, running as that agent's static Unix user, with a per-agent socket named for the agent. Instances are created and removed by kbi-apply (ADR-0002) when an agent is added or removed, and are socket-activated on demand.
2. Each instance is sandboxed: strict system protection, private temporary directory and devices, NoNewPrivileges, an empty capability set, and a system call filter. The agent's home directory is mode 0700 and readable only by that agent and the administrator.
3. Writable and extra readable paths are explicitly granted per agent by the admin and rendered by kbi-apply into a drop-in. Resource limits (memory, tasks, CPU) are set per agent. Commands launched by execute_command live in the instance's cgroup, so limits and cleanup are per agent.
4. Network access for core-fs instances defaults to denied, granted explicitly per agent (proposal; see open items).
5. Tier 1 is split. Read-only tools (read_file, list_directory, search_files, grep) are listed for every agent and are bounded by Unix permissions of the agent's own user. Write_file and execute_command are listed and callable only for agents in a new group, kbi-exec, which agent creation does not grant by default. The kernel enforces this at listing time and at call time.
6. The routing table becomes keyed by agent and server for servers declared per-agent. A system-server manifest field marks a server as per-agent scoped, which lets the design extend to other identity-dependent servers later.
7. Core-fs leaves the hardcoded boot sequence. The remaining eagerly started system servers are policy, registry, sampling, and agent-gateway.

### Consequences

- Filesystem authority is now ordinary Unix permissions plus systemd sandboxing, per agent, which matches the platform's stated model.
- The kernel connects to a per-agent socket and tracks per-agent connection state, adding one more dimension to the state machine from ADR-0001.
- Agent removal must stop the instance, disable its units, and remove its drop-in through kbi-apply.
- Default-deny network breaks common coding workflows (git, package managers) until the admin grants access.

### Alternatives considered

- Keep one core-fs service and enforce boundaries in application code: rejected; a DynamicUser service cannot assume other identities without privileges the design is trying to avoid.
- Spawn per-call helpers with systemd-run using the agent's UID: workable, but loses a persistent per-agent cgroup and adds per-call start cost. Not rejected permanently.

---

## ADR-0004: Wire format for namespaced names

Status: Proposed
Superseded in part by: ADR-0013 (d3, d4, d5)
Amended by: ADR-0011 (d2); ADR-0013 (d5, d6); ADR-0018 (d6)
Supersedes: Section 6 routing settings; the slash-separated namespacing in the README and Sections 2 and 11

### Context

Tools are namespaced with a slash, for example postgres/query. Some clients and APIs restrict tool names to letters, digits, underscore, and hyphen, with a length limit of 64 characters. A slash would be rejected or mangled by those clients, so aggregated tool lists would fail for exactly the agents the platform targets.

### Decision

1. The wire form is the server name, a double underscore, then the tool name, for example postgres__query. The slash form remains only in documentation, CLI output, and logs.
2. Server names must match lowercase letters and digits with single internal hyphens. Because server names cannot contain underscores, the kernel splits on the first occurrence of the double underscore and the split is unambiguous even when tool names begin with underscores or contain them.
3. Tool names must use only letters, digits, underscore, and hyphen. The registry rejects manifests that violate this. If a live server returns a tool name outside the pattern, the kernel excludes that tool from aggregation and writes an audit entry; it does not rewrite names.
4. Length budget: up to 20 characters for the server name, 2 for the separator, and 42 for the tool name, totaling at most 64. The registry enforces this at install.
5. Prompts use the same scheme. Resource URIs are rewritten into a kernel-owned scheme that embeds the server name and the percent-encoded original URI, and the kernel reverses the mapping for reads, subscriptions, and resource updated notifications. Resource templates follow the same rule. The read_skill meta-tool addresses servers by plain server name.
6. The separator setting in the kernel configuration stays, but defaults to the double underscore and is validated at startup: it must fit the allowed character set and must not be able to appear in a server name. The tool collision setting now applies only to duplicate names within a single server, since cross-server collisions are impossible by construction.

### Consequences

- Existing examples change from slash to double underscore on the wire.
- Server authors with dotted or otherwise unusual tool names must rename them.
- Logs and the CLI need a display formatter that converts back to the readable slash form.

### Alternatives considered

- Keep the slash and rely on clients to cope: rejected; the failure would be client-specific and hard to diagnose.
- Per-client alias mapping: rejected as extra state with no benefit over a single safe wire format.

### Verification needed

Check the tool name rules in the 2025-11-25 MCP specification and in each target client and API. The review recalls a pattern of letters, digits, underscore, and hyphen with a 64-character limit for at least one major API; confirm it.

---

## ADR-0005: Transport adapters and the egress proxy

Status: Proposed
Superseded in part by: ADR-0016 (open item on token refresh)
Amended by: ADR-0007 (d3 to d5); ADR-0010 (d7, d10); ADR-0011 (d7); ADR-0012 (d6, d7); ADR-0016 (d6, d7, d10)
Supersedes: The network sections of the manifest schema and the Ring 1 and Ring 2 network profiles (Sections 3.4, 3.5, 4.1)

### Context

The platform assumes every server speaks MCP over a socket it can accept on. Many existing servers are stdio-only, and many others are remote HTTP services, often with OAuth. The Ring 2 profile uses a private network namespace with no network, which is compatible with neither remote servers nor servers that call external APIs. The existing Ring 1 approach of IP address allow-lists cannot express hostnames.

### Decision

1. The manifest declares a transport: socket, stdio, or http. For http, it declares whether the endpoint is local (started by the server's own process inside the sandbox) or remote (a URL).
2. Socket servers are native, per ADR-0001.
3. Stdio servers run behind kbi-shim, a small non-MCP helper that becomes the unit's entry point. The shim accepts the listening descriptor and one connection, starts the unmodified server as a child with pipes, and bridges newline-delimited JSON-RPC. Child standard error goes to the journal. If the child exits, the shim closes the connection and exits so the kernel's reconnection path runs. The child shares the unit's sandbox and cgroup.
4. Local HTTP servers: the shim starts the child, which listens on loopback inside the unit's private network namespace, and the shim acts as a Streamable HTTP client to it, handling streaming responses and session identifiers.
5. Remote HTTP servers: the shim acts as a Streamable HTTP client to the remote endpoint through the egress proxy described below.
6. Network modes in the manifest become none, direct, or proxied. Direct keeps address-range allow-lists and ports for non-HTTP protocols and fixed internal destinations, such as the postgres example; it is restricted to Ring 1 and above. Proxied declares allowed host and port pairs and runs with a private network namespace.
7. Kbi-egress is a forward proxy that supports CONNECT only, with no TLS interception. Each proxied server gets its own proxy instance (a systemd template unit) with its own socket, mounted read-only into that server's sandbox; the instance serves only that server's allow-list, so no identification step is needed. It enforces the approved host and port allow-list, performs DNS resolution itself, and rejects resolved private, loopback, and link-local addresses unless the approval record covers them explicitly (protecting against DNS rebinding and server-side request forgery). Every connection is logged to the journal.
8. Inside the private namespace, the shim runs a loopback relay to the egress socket and sets proxy environment variables for the child. Clients that ignore proxy settings fail closed with no network.
9. Rings: Ring 2 allows socket and stdio transports with network mode none. Remote HTTP and proxied or direct network access require Ring 1 or higher.
10. OAuth consent is an admin action through a new CLI command; agents and servers can never initiate it. Credentials are stored root-only and delivered to the service as systemd credentials. Token refresh by the shim and where rotated tokens persist are open (see open items).

### Consequences

- Three transports and two helpers (shim and egress) add moving parts, but servers need no modification.
- The manifest schema gains a transport field, a network mode, a host and port list for proxied mode, and an authentication block listing credential names.
- Approval records (ADR-0002) now cover hosts and ports as well as address ranges.
- The shim implements MCP's HTTP client behavior, which tracks specification changes and needs tests against real servers.

### Alternatives considered

- TLS-intercepting proxy to inject credentials or inspect traffic: rejected; it weakens end-to-end security and requires distributing a trust anchor to sandboxes.
- Container runtime for non-native servers: out of scope for this package.
- Giving remote servers direct network access with address allow-lists: rejected; addresses change and hostnames are the admin's unit of intent.

---

## ADR-0006: Component inventory, boot sequence, and documentation amendments

Status: Proposed
Superseded in part by: ADR-0017 (d3)
Amended by: ADR-0008 (d2); ADR-0009 (d6); ADR-0010 (d5, d6)
Depends on: ADR-0001 to ADR-0005

### Context

The decisions above change what the platform consists of, and several statements in the existing documents become inaccurate.

### Decision

1. The README claim of "one custom component" is replaced by: one message router (the kernel) plus three single-purpose, non-MCP helpers (kbi-shim, kbi-apply, kbi-egress). The router remains the only component that implements MCP aggregation, policy enforcement, and sampling relay.
2. Directory structure gains crates for the shim, apply helper, and egress proxy, a polkit rule under the configuration directory, units for the helpers, and per-agent core-fs template units. The system server list drops the single core-fs unit pair in favor of the templates.
3. Boot sequence: system server sockets, the egress socket units, and the apply socket are created at step 2. Step 9 (core-fs) is removed. Steps 5 to 8 stay eager for policy, registry, sampling, and agent-gateway. All other servers connect lazily.
4. The group matrix adds kbi-exec. The agent creation command gains no default exec membership.
5. Filesystem layout adds: per-agent core-fs sockets, per-server egress sockets, the policy staging directory, the approvals directory, and the credentials directory.
6. The CLI gains commands to grant or revoke exec, allow a path for an agent, and run authentication for a server. Existing commands for policy refresh, install, and agent management route through kbi-apply.
7. The manifest schema and its JSON Schema gain the transport, network mode, hosts, and authentication fields from ADR-0005, and the tool name constraints from ADR-0004.
8. The tool aggregation description in the README, Section 11, and the CLI reference is updated for the double-underscore wire format.

### Consequences

- The "everything else is delegated to systemd" story remains true for supervision and sandboxing, but now has three small helpers to explain honestly.
- Implementation phases need adjusting: kbi-apply belongs before the policy server phase, and shim and egress belong with the registry phase or just after.

---

## Not addressed and open items

Review findings not covered in this package: the SO_PEERCRED and agent-launch model (human-launched agents reporting the human's UID, group lookup, PID reuse, and cache invalidation on revocation); the per-server versus per-tool permission granularity; sampling content inspection and prompt-injection exposure; and the documentation nits (system server count wording, ring precedence rules, and the select loop). Some of these will interact with ADR-0002 (cache invalidation) and ADR-0003 (identity of agent processes).

Open questions raised by these records:

- Token refresh in ADR-0005: who refreshes OAuth tokens, and where rotated tokens persist if credentials are delivered read-only.
- Network default for core-fs in ADR-0003: default deny is the safe choice but may be impractical for coding agents.
- Whether write_file and execute_command should be separate gates rather than sharing kbi-exec.
- Whether transient units (ADR-0002 alternatives) are preferable to generated unit files.
- Verification items listed in ADR-0001, ADR-0002, and ADR-0004.
