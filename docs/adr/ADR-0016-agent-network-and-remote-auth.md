# ADR-0016: Network access for agents, and remote server authorization

Date: 2026-11-05
Status: Proposed
Amended by: ADR-0021 (d3)
Supersedes: The core-fs network drop-in in architecture.md Revision 2 section 3.6 (`PrivateNetwork=no` with `IPAddressAllow`); ADR-0003 decision 4 (default-denied network); the ADR-0005 open item on token refresh
Amends: ADR-0005 decisions 6, 7 and 10; ADR-0009 decision 2 (agent record network field); ADR-0010 decision 3 (ownership table) and decision 6 (approval record contents); ADR-0011 decision 1 (agent egress socket); Revision 2 sections 3.7, 3.9, 4.3 and 12
Source: audit findings A7, C4, C5 and C6 (kbi-audit-2026-10-20.md)

## Context

**Agent network access uses address lists (A7).** A core-fs network grant is `PrivateNetwork=no` with `IPAddressAllow` ranges. ADR-0005 rejected this form for servers, because addresses change and hostnames are what the admin means. The example grant also allows no resolver, so name resolution fails. Coding agents need hostnames such as github.com, crates.io, PyPI and npm.

Most of the tools agents run honour `HTTPS_PROXY`, including git over HTTPS, cargo, pip, npm and curl. ssh, raw sockets and tools that ignore proxy variables do not. An adopted login account already has full network access outside KBI.

**OAuth reaches more hosts than the endpoint (C4).** MCP authorization involves:

- protected-resource metadata on the MCP host;
- authorization-server metadata;
- the authorization server's token endpoint, usually on another host.

The shim refreshes tokens from inside the sandbox. A proxied allow-list holding only the MCP endpoint blocks refresh, and the server fails when its first token expires.

**Rotated tokens cannot be saved (C5).** Credentials arrive through `LoadCredential` and are read-only. OAuth 2.1 requires refresh-token rotation for public clients, so each refresh invalidates the previous refresh token. After a restart the shim would use an invalidated token.

**The egress proxy only handles HTTPS (C6).** Kbi-egress supports CONNECT only, so a remote endpoint on plain `http://`, such as an MCP server on another machine on the LAN, cannot be proxied.

## Decision

### Agent network modes

1. The agent record's network field takes one of three modes:

   | Mode | Effect on the agent's core-fs instance |
   |---|---|
   | `none` | `PrivateNetwork=yes`; only Unix sockets |
   | `proxied { hosts }` | `PrivateNetwork=yes`, plus a per-agent egress proxy enforcing the host and port list |
   | `full` | `PrivateNetwork=no`, with no address filtering |

   The `IPAddressAllow` form is removed.
2. Defaults: `full` for adopted accounts, `none` for accounts KBI creates. Root changes the mode with `kbi agent network <user> none|proxied|full [--host host:port ...]`.
3. In `proxied` mode:
   - Kbi-apply enables `kbi-agent-egress@<user>`, a separate template from server egress (ADR-0011), listening on `/run/kbi/egress/agents/<user>.sock`.
   - Its allow-list is rendered from the agent record into `/etc/kbi/generated/agents/<user>/egress.toml`.
   - The socket is bound into the core-fs instance's `RuntimeDirectory=`, as in ADR-0012 decision 1.
   - Core-fs runs a loopback relay inside its private network namespace, as the shim does in ADR-0005 decision 8, and sets `HTTPS_PROXY`, `HTTP_PROXY` and `NO_PROXY` for every command it executes.
   - Name resolution happens in the proxy.
   - The non-public address ranges in ADR-0012 decision 14 are refused unless the agent record's host list names the destination explicitly, for example a NAS on the LAN.
   - Commands that ignore the proxy variables have no network.
4. Root agents' core-fs instances are unsandboxed (ADR-0014) and have no network mode.

### Remote server authorization hosts

5. `kbi server auth <name>` runs as root in the CLI, outside any sandbox. It:
   - performs MCP's authorization discovery: protected-resource metadata, then authorization-server metadata;
   - runs the consent flow in the user's browser, with a local redirect listener;
   - records the authorization server's hosts, including the token endpoint, in the approval record as `auth_hosts`, and shows them to root.
6. A proxied server's egress allow-list is the union of the approval's `hosts` and its `auth_hosts`. Kbi-apply renders it. Running `kbi server auth` again re-discovers the hosts and updates `auth_hosts`.

### Rotated tokens

7. The credential written by `kbi server auth` is the seed. The shim stores rotated tokens in its unit's `StateDirectory=` (file mode 0600, owned by the unit's user), together with a hash of the seed they derive from.
8. At start, the shim uses the stored token if its recorded seed hash matches the current seed. Otherwise it uses the seed and discards the stored token. Re-authorizing therefore takes effect without anyone touching the dynamic user's state directory.

### Plain HTTP endpoints

9. `proxied` mode requires `https://` endpoints and destinations.
10. A remote endpoint on plain `http://` uses `direct` mode. Its address and port go in the approval record, and the `resolver: system` option from ADR-0012 is available. The install review states that the endpoint is unencrypted and uses direct mode.

### Ownership table additions

11. The ADR-0010 ownership table gains:

    | File | Writer | Source of truth | Check | Readers |
    |---|---|---|---|---|
    | `/etc/kbi/generated/agents/<user>/egress.toml` (0600 root) | kbi-apply | agent record | none | `kbi-agent-egress@<user>` via LoadCredential |
    | Rotated tokens in the server's StateDirectory | shim | seed credential and refresh | seed hash | shim |

    The approval record gains `auth_hosts`.

## Consequences

- Agents get hostname-based network access that matches how admins think about it, or full access where root chooses it.
- Adopted login accounts keep working with the network by default. Created accounts start isolated.
- Remote servers keep working across token refreshes and restarts.
- LAN MCP servers over plain HTTP work through direct mode, visibly marked as unencrypted.
- Core-fs gains a loopback relay, the same code the shim uses.
- The CLI gains `kbi agent network`.

## Alternatives considered

- **Keep IP allow-lists for agents.** Rejected for the reasons in ADR-0005.
- **Default `none` for every agent.** Rejected. Adopted accounts already have full network outside KBI, and restricting them only inside core-fs adds friction without isolation.
- **Have kbi-apply rewrite the credential on each refresh.** Rejected. It requires a channel from a sandboxed server to a root helper.
- **Make kbi-egress a full HTTP forward proxy, so it can handle plain HTTP.** Rejected. It means parsing HTTP in the proxy for a case that direct mode covers.
- **List authorization hosts by hand in the manifest.** Rejected. The hosts are discoverable, and manifests are written by untrusted authors.

## Verification needed

- Confirm the authorization discovery sequence in MCP 2025-11-25 (protected-resource metadata, then authorization-server metadata) and which hosts the shim contacts during refresh.
- Confirm that the common agent tools (git, cargo, pip, npm, curl and the Node and Python HTTP libraries) honour `HTTPS_PROXY` through a loopback relay, and record the ones that do not.
- Confirm that a DynamicUser service's `StateDirectory=` persists across restarts and package updates. ADR-0010 updates replace the package directory, not the state directory.
