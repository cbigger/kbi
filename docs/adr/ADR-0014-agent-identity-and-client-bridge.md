# ADR-0014: Agent identity, the client bridge, and core-fs for any account

Date: 2026-11-05
Status: Proposed
Amended by: ADR-0022 (d14)
Amends: ADR-0003 decisions 1 and 2 (per-agent core-fs identity, home directory and sandbox), ADR-0007 decisions 10, 21 and 22 (which connection a session's capabilities and relays refer to), ADR-0009 decision 10 (root agents), ADR-0011 decision 6 (adopted accounts), ADR-0009 decision 14 (kbi-apply writable paths); architecture.md Revision 2 sections 3.6, 8.3 and 9 (agent home directories)
Source: audit finding D1 (kbi-audit-2026-10-20.md)

## Context

The kernel identifies an agent by the UID of the process connected to `kernel.sock` (SO_PEERCRED). The documents never explain how an agent client comes to connect under an agent account. Two pieces are missing.

**Clients cannot reach a Unix socket.** Claude Code, Cursor and similar clients start MCP servers as stdio subprocesses from a configuration entry (command and arguments). They cannot be pointed at `/run/kbi/kernel.sock`. Revision 2 has no bridge.

**The account a client runs as.** A client the desktop user launches runs as that user. Under the old `agent-<name>` scheme, that UID matched no agent. ADR-0011 now lets root make any account an agent, created or adopted, and ADR-0009 serves any permitted peer, including root. Three setups follow:

- An adopted login account: the human's own account is an agent, and their client connects as themselves.
- A dedicated account, such as `claude`, under which the client is started by ordinary Linux means.
- Root: a uid-0 client is a root agent with full access.

**Core-fs assumptions.** The core-fs template (ADR-0003) assumes a home directory under `/var/lib/kbi/agents/` and sets `ProtectHome=yes`. For an adopted login account this hides the user's own home directory from their agent. For a root agent, the sandbox would restrict root.

**Several clients per account.** One account may run several clients at once, such as an agent and its sub-agents. ADR-0007 keys sessions by agent and server, but its rules for capabilities and relays refer to "the agent" as if it had a single connection.

## Decision

### Client bridge

1. The `kbi` command gains `kbi connect`, a stdio bridge. It connects to `/run/kbi/kernel.sock` and copies newline-delimited JSON-RPC between its standard input and output and the socket, in both directions. It exits when either side closes. It does not interpret messages.
2. Clients configure KBI as a single ordinary MCP server, for example `{"command": "kbi", "args": ["connect"]}`. The bridge runs as the client's user, so SO_PEERCRED identifies the account that launched the client.
3. A client can connect only if its account may open `kernel.sock`, which is mode 0660, group `kbi-agents`, or if it is root. That is, it must be an agent account or root.

### Launching agents

4. KBI does not launch agents or define how they are launched. Any ordinary Linux method that runs the client under the agent's account works, and is documented, for example:
   - the user's own login session;
   - `run0 -u <user>` and `sudo -u <user>`;
   - `machinectl shell <user>@`;
   - a systemd user service with lingering enabled;
   - a system unit with `User=<user>`.
5. KBI ships an example unit for headless agents in its documentation. It is not part of the platform's units.

### Several connections per account

6. Every connection from the same account is the same agent. All of them share that agent's sessions to servers (ADR-0007), its permissions, its core-fs instance and its budgets.
7. A relayed sampling or elicitation request goes to the connection that sent the originating request, as determined by ADR-0007's attribution rules. If that connection did not declare the capability, the kernel uses fallback sampling where it is configured and allowed. Otherwise it returns an error to the server.
8. A session advertises a capability to a server if any of the agent's live connections declared it (ADR-0007 decision 10).
9. `roots/list` is answered from the connection that sent the originating request when the server request is attributable to one. Otherwise it is answered from the agent's longest-lived connection that declared roots.

### Core-fs for any account

10. The account's home directory is resolved through NSS. Kbi-apply renders it into the per-agent drop-in as `WorkingDirectory=`, `Environment=HOME=` and a writable path. Accounts that KBI creates get home directories as `useradd` assigns them (ADR-0011), unless the agent record overrides them. The fixed `/var/lib/kbi/agents/<name>` location is removed.
11. Non-root core-fs instances use `ProtectHome=tmpfs` together with `BindPaths=<home>`. The agent sees its own home directory and nothing else under `/home`, `/root` or `/run/user`. Additional paths come from the agent record's path grants (ADR-0009). The rest of the ADR-0003 sandbox applies unchanged.
12. A root agent's core-fs instance (`kbi-core-fs@root`) runs as root without sandbox directives. Kbi-apply renders it from a separate template that contains only the socket, `ExecStart` and logging settings. Gated tools are available to root agents (ADR-0009 decision 10).
13. Per-agent sockets stay at `/run/kbi/agents/<user>/core-fs.sock` (ADR-0011), including for root.
14. Kbi-apply creates home directories for accounts it creates, so its unit sets `ProtectHome=no` and adds the home base directory from `useradd`'s defaults (normally `/home`) to its `ReadWritePaths=`.

## Consequences

- Any MCP client that can launch a stdio server can use KBI without modification.
- An agent's identity is the Unix account its client runs as. Root controls that identity with ordinary Linux tools.
- Adopted login accounts work naturally: the agent sees the user's own home directory through core-fs, and root agents are not restricted.
- Sub-agents of one account share sessions, so stdio servers behind the shim run one child per agent, not one per sub-agent. Uncorrelated servers with sampling or elicitation serialize calls across the agent's sub-agents (ADR-0007 decision 13).
- The CLI grows the `connect` subcommand. It is small and must be robust to closed pipes and partial lines.
- The filesystem layout loses `/var/lib/kbi/agents/`.

## Alternatives considered

- **A localhost Streamable HTTP endpoint for clients.** Rejected. TCP connections carry no peer credentials, so identity would need tokens. Every client supports stdio servers.
- **KBI launches agents itself.** Rejected. It would duplicate session and service management that Linux already provides, and would constrain how users run their clients.
- **A separate agent identity per connection, so each sub-agent is its own agent.** Rejected. Sub-agents run as the same account and share its permissions. Separate identities would need separate accounts, which root can create if wanted.
- **Sandbox root agents' core-fs.** Rejected. Root is root.

## Verification needed

- Confirm that `ProtectHome=tmpfs` with `BindPaths=` of the account's home directory exposes exactly that directory, for home directories under `/home` and elsewhere. Confirm the behaviour when the home directory is itself a symlink or on another mount.
- Confirm SO_PEERCRED reports the bridge's credentials when the bridge is started by a client running under `run0`, `sudo -u` and a lingering user service.
- Test the bridge with target clients: Claude Code, and at least one other stdio-capable client.
