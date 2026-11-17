# ADR-0020: Server identity: static service accounts and per-agent instancing

Date: 2026-11-05
Status: Proposed
Amended by: ADR-0028 (d6)
Supersedes: `DynamicUser=yes` for installed servers and system servers (architecture.md Revision 2 and Revision 3, sections 3.3 and 3.7 to 3.9); "DynamicUser" as an element of the Ring 1 and Ring 2 floors (ADR-0002 d5 as carried by ADR-0008); Revision 3's treatment of per-agent instancing for packages as shipped-only
Amends: ADR-0003 d6 (per-agent scoping extended to packages), ADR-0008 d1 and d3 (request fields and request types), ADR-0009 d14 to d16 (server accounts handled by the same back ends; system-server accounts in sysusers.d), ADR-0010 d3 and d16 (ownership table; uninstall), ADR-0011 d1 (per-agent socket directory), ADR-0012 d2 (scope of the `BindPaths=` rule)
Source: design review following kbi-decision-register.md section 27, item 4

## Context

Every MCP server unit since the original design uses `DynamicUser=yes`. No document records why. The original documents describe servers as running under "sandboxed service accounts" and "dedicated service accounts", and DynamicUser was the mechanism chosen for that intent.

With DynamicUser, systemd allocates a transient UID when the service starts, keeps persistent files under `/var/lib/private/`, and forces a hardening set:

- `ProtectSystem=strict`;
- `ProtectHome=read-only`;
- `PrivateTmp`;
- `RemoveIPC`;
- `NoNewPrivileges`;
- `RestrictSUIDSGID`.

Each server gets its own UID with no account management.

The costs have shown up repeatedly:

- `BindPaths=` is forbidden with DynamicUser (B2, ADR-0012 d2).
- State sits behind `/var/lib/private` symlinks whose interaction with the `/var/lib/kbi` tree is unverified.
- Root cannot grant a dynamic user anything with ordinary tools: no `chown`, ACLs, group membership through `usermod`, or database peer-authentication role. The only route is static groups written into the unit.
- Files show bare numeric owners when the service is not running.
- A dynamic user cannot represent a server that should act as the agent.

That last point conflicts with KBI's direction: an environment where agents are Linux users and MCP servers behave like applications. On a Linux desktop:

- **System services** run as their own system accounts, are shared by every user, and are reached through sockets.
- **Applications** run as the user who uses them.

MCP servers come in both kinds:

- **Service-like:** API bridges, database clients and shared tools.
- **Application-like:** filesystem, git, mail and calendar, browser profiles and desktop integration. In ordinary MCP setups, stdio servers already run as the user.

Revision 3 left per-agent instancing for packages open. Revision 2 had tied it to Ring 0, which mixes how far code is trusted with whose identity it runs under.

## Decision

### Identity is separate from the ring

1. A server's identity and its ring are independent. Identity determines the account a server process runs under. The ring determines how tightly it is sandboxed.

   Installed servers have one of two identity kinds, declared in the manifest as `runtime.instancing` and approved by root:

   - `shared`, the default: one instance serves every permitted agent and runs as the server's own account.
   - `per-agent`: one instance per permitted agent, running as that agent's account.

### Accounts

2. A shared installed server runs as a static per-server system account named `kbi-mcp-<name>`:

   - The prefix keeps it distinct from distribution accounts. A distribution `postgres` user never collides with `kbi-mcp-postgres`.
   - The name is at most 28 characters.
   - The account is created by kbi-apply at install, through the account back end of ADR-0009 (userdb or shadow-utils), with a UID from the system range in `login.defs`.
   - Its home directory is its state directory, its shell is `nologin`, and its primary group has the same name.
   - It is never a member of `kbi-agents`, so it can never connect to the kernel as an agent.
3. The system servers run as static accounts created at platform install through `sysusers.d`: `kbi-policy`, `kbi-registry`, `kbi-sampling` and `kbi-agent-gw`. Policy's unit keeps `SupplementaryGroups=kbi-apply-units`.
4. Egress proxy instances (`kbi-egress@` and `kbi-agent-egress@`) keep `DynamicUser=yes`. They are stateless and never need access granted to them, so DynamicUser's costs do not apply, and its automatic per-instance isolation is what they need.
5. The kernel (`kbi-kernel`), kbi-apply (root) and core-fs (the agent's account) are unchanged.

### Hardening and state without DynamicUser

6. The Ring 1 and Ring 2 floors in kbi-apply no longer require DynamicUser. Each floor requires:
   - a dedicated non-root identity: the server's own account (shared) or the agent's account (per-agent);
   - the hardening DynamicUser used to imply, set explicitly by every server template: `ProtectSystem=strict`, `PrivateTmp=yes`, `RemoveIPC=yes`, `NoNewPrivileges=yes`, `RestrictSUIDSGID=yes`;
   - `ProtectHome=yes` for shared servers, and `ProtectHome=tmpfs` for per-agent servers (decision 12).

   The other floor elements of ADR-0002 d5 and Revision 3 section 3.4 are unchanged.
7. Shared servers keep their state in `StateDirectory=kbi/servers/<name>` (Ring 2: `kbi/sandbox/<name>`), directly under `/var/lib/kbi`, owned by the server account, mode 0700. There is no `/var/lib/private` indirection. ADR-0012 d2 (no `BindPaths=` with DynamicUser) now applies only to the egress units, which are the remaining DynamicUser units.
8. Root may grant server accounts access with ordinary Linux tools, such as group memberships, ACLs, file ownership or database roles. Kbi-apply never reverts such changes, consistent with ADR-0009 d8, and `kbi doctor` reports them for information only.

### Server account lifecycle

9. At install, kbi-apply creates the server account before it writes and enables the units (ADR-0010 d14, step 5).
10. At uninstall, kbi-apply removes the account, following `userdel` conventions. The server's state directory is kept unless `kbi uninstall --purge` is given, which is equivalent to `userdel -r`.
11. If a server is installed again under the same name and its state directory was kept, kbi-apply creates the account again and assigns the kept state directory to the new account. It reports this in the install output and the audit log. Keeping the state on uninstall was root's choice, and reuse is its purpose.

### Per-agent instancing for packages

12. A package with `instancing: per-agent` is approved explicitly by root. The approval record stores `instancing: per-agent` and `home_access: none | read-only | read-write`. The install review states that the server "runs as each agent's account and has that agent's file access" to the extent of `home_access`.

    The ring floors bound `home_access`:

    - Ring 1 allows any value.
    - Ring 2 allows `none` or `read-only`.

    A Ring 2 per-agent server with `home_access: none` still gains isolation between agents, because each agent's instance is a separate process under a separate UID.

13. Kbi-apply renders, once per server, a pair of template units from the typed request: `kbi-mcp-<name>@.socket` and `kbi-mcp-<name>@.service`. A new request type for per-agent servers covers them.
    - The socket listens on `/run/kbi/agents/<user>/<name>.sock` (0660, group `kbi-system`), the per-agent directory ADR-0011 reserved for this purpose.
    - The service runs with `User=%i` and the ring's sandbox. It uses `ProtectHome=tmpfs` with the agent's home bound in according to `home_access`, resolved through NSS as in ADR-0014 d10.
    - Network follows the approval. In proxied mode every instance uses the server's single `kbi-egress@<name>`, because the allow-list belongs to the server.
    - Per-instance state lives in `StateDirectory=kbi/per-agent/<name>/%i`, owned by the agent.
14. Kbi-apply enables an instance for each agent whose record lists the server, and disables it when the server is removed from the record or the agent is removed. Uninstalling the server disables every instance before removing the templates.
15. For a root agent, a per-agent instance runs as root, with the ring's sandbox and the approval's limits applied. The sandbox exists to contain third-party package code, which is a non-root threat even when the agent is root. The install review notes that root agents receive an instance.
16. The kernel routes per-agent servers by (agent, server), as for core-fs (ADR-0003 d6, ADR-0007 d1). Each agent's session reaches its own instance. ADR-0007's attribution and serialization rules apply unchanged. The session cap does not apply, because each instance serves exactly one agent.

### Ownership table

17. The ADR-0010 ownership table gains these rows:

    | File or object | Writer | Source of truth | Check | Readers |
    |---|---|---|---|---|
    | `kbi-mcp-<name>` account | kbi-apply | install and uninstall | name grammar | systemd, NSS |
    | `/etc/systemd/system/kbi-mcp-<name>@.{service,socket}` | kbi-apply | typed per-agent request | ring floor and approval | systemd |
    | `/var/lib/kbi/per-agent/<name>/<user>/` | the instance | the instance | none | the instance |

## Consequences

- Servers are real Linux accounts that root can administer with standard tools, and their files have stable, readable owners.
- KBI can host application-like servers that act as the agent, which fits the agent-as-Linux-user direction.
- The hardening that DynamicUser forced is now explicit in the templates and the floors, and visible in every rendered unit.
- Kbi-apply manages server accounts, reusing the account back ends it already has for agents.
- The `/var/lib/private` verification item disappears. New verification items cover per-agent templates and root-agent instances.
- Implementation phases change:
  - Phase 4 (kbi-apply) gains server accounts.
  - A new phase for per-agent packages follows the transport phase, because it reuses the core-fs sandbox and the shim.

## Alternatives considered

- **Keep DynamicUser for all servers.** Rejected. It cannot represent per-agent servers, root cannot grant it access with ordinary tools, and its restrictions caused several defects.
- **One shared static account for all servers.** Rejected. Servers could read each other's state and signal each other's processes.
- **Tie per-agent instancing to a Ring 0 grant.** Rejected. Ring describes sandbox strictness, not identity, and the Ring 0 system-server shape is wrong for a server that runs as the user.
- **Static accounts for egress proxies.** Rejected. They hold no state and need no grants, and DynamicUser isolates instances automatically.
- **Run root agents' per-agent instances unsandboxed, like root's core-fs.** Rejected. Core-fs is KBI's own code. Package code is third-party, and the ring sandbox exists to contain it.

## Verification needed

- Confirm that systemd creates `StateDirectory=` with correct ownership for a static `User=`, including for a kept directory whose owner was a previous account, and how far ownership is adjusted (top-level only, or recursively).
- Confirm that template units rendered by kbi-apply into `/etc/systemd/system`, with `User=%i`, instantiate correctly for usernames accepted under ADR-0011 d7.
- Confirm the effective authority of a root-run per-agent instance with an empty capability bounding set, `ProtectSystem=strict` and `ProtectHome=tmpfs`. In particular, check access to root-owned files that the sandbox leaves visible.
- Confirm that userdb and shadow-utils back ends create system accounts from the system UID range for `kbi-mcp-<name>`.
