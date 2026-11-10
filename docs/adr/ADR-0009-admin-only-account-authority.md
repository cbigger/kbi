# ADR-0009: Account changes come only from root, and revocation is immediate

Date: 2026-10-21
Status: Proposed
Amended by: ADR-0010 (d11); ADR-0011 (d2, d6, d13); ADR-0014 (d10, d14); ADR-0016 (d2); ADR-0019 (d1); ADR-0020 (d14 to d16); ADR-0022 (d14, d15)
Supersedes: ADR-0002 decision 3 (account verbs submitted by agent-gateway) and the account rules in ADR-0002 decision 5; architecture.md Revision 2 section 3.5 ("Accounts" rule and the kbi-apply-accounts socket), section 8.1 (kbi-apply-accounts group), section 8.4 (service account note) and the `account_requests` setting in section 6.1
Amends: ADR-0003 decision 3 (source of per-agent path grants), ADR-0006 decision 6 (CLI routing), ADR-0008 decision 10 (request channels), Revision 2 sections 2, 3.4, 6, 9, 12 and 13
Source: audit findings A3, B9 and D2 (kbi-audit-2026-10-20.md)

## Context

An agent's privileges are its Unix group memberships. Under ADR-0002 and Revision 2, agent-gateway is a Ring 0 MCP server running as an unprivileged service user in `kbi-apply-accounts`. It submits account requests to kbi-apply: create an agent user, change its groups, remove it. That makes agent-gateway, a non-root component, a source of privilege.

**A non-root component can grant privileges.** Kbi-apply's account rules in section 3.5 allow "the kbi-server- prefix, kbi-exec, and the platform groups". No approval is needed for `kbi-server-<name>` memberships or for `kbi-exec`. A compromised agent-gateway can therefore give any agent every server, shell access through core-fs, and even `kbi-system`, which owns every server socket and lets the agent bypass the kernel entirely. This contradicts ADR-0002's invariant that a compromised Ring 0 server cannot widen privileges.

**Who may request account changes is undefined.** Agent-gateway exposes `create_agent`, `set_agent_permissions` and `disconnect_agent` as MCP tools. The CLI is described as wrapping system servers' MCP tools over a local kernel connection. Nothing defines whether an ordinary agent session can reach those tools. If it can, an agent can grant itself anything.

Two related problems:

- **Revocation is delayed (D2).** Permissions are resolved at connect and cached for `policy_cache_ttl_secs = 300`, so a revoked grant keeps working on live sessions.
- **Broad `/etc` write access (B9).** Kbi-apply needs `ReadWritePaths=/etc` because shadow-utils rewrites `/etc/passwd`, `/etc/group` and `/etc/shadow` through temporary files in `/etc`.

These are threats from non-root components. Root is root: root may give any account any group by any means. The design must not limit root, and must not refuse or penalize the results of root's choices.

## Decision

The authority to change accounts belongs to root alone. No MCP component holds it.

### Agent-gateway becomes read-only

1. Agent-gateway keeps permission resolution, tier classification and system-prompt generation. It loses:
   - the `create_agent`, `set_agent_permissions` and `disconnect_agent` tools;
   - its account-request code (`user_mgmt.rs`);
   - its membership in any kbi-apply group.

   The `kbi-apply-accounts` socket and group are removed.

### Agent records and the admin channel

2. Each agent created through KBI has a declarative agent record at `/etc/kbi/agents/<name>.toml` (0600 root). It lists:
   - the servers the agent may use;
   - whether it has exec;
   - core-fs path grants and network grant;
   - resource limits;
   - any additional groups root wants the agent in, with no restriction on which groups.

   The record also allows overriding the default shell and home directory. The record is what the KBI tools manage. It is not a limit on what root can do by other means.
3. The root CLI writes agent records with `kbi agent add`, `grant`, `revoke`, `grant-exec`, `revoke-exec`, `allow-path`, `deny-path` and `remove`. It then asks kbi-apply to apply that agent's record.
4. The CLI reaches kbi-apply over an admin socket, `/run/kbi/apply-admin.sock` (0600 root). Kbi-apply requires SO_PEERCRED uid 0 on it. Requests name the agent or server to apply. Kbi-apply reads the authoritative record itself.
5. When a record lists a group that lets the agent bypass the kernel (`kbi-system`, `kbi-apply-units`), the CLI prints a warning saying so. It does not refuse.
6. UID and GID allocation, the agent name grammar, and add and remove behaviour follow ADR-0011.

### Applying records

7. Kbi-apply applies agent records when root asks and at boot. Applying a record:
   - creates missing users and groups;
   - adds the memberships the record lists;
   - removes memberships that a previous version of the same record listed and the current one does not.
8. Kbi-apply never reverts or removes account changes that root made by other means, such as `usermod`, editing the userdb files, or adding a non-agent user to a `kbi-server-*` group. It never refuses or taints an agent because of them. `kbi doctor` lists differences between records and real accounts, for information only.

### The kernel serves what the system says

9. When a client connects to `kernel.sock`, the kernel takes the peer's UID from SO_PEERCRED and reads the account's groups itself through NSS. Permissions come from those groups, however they were set. A compromised agent-gateway therefore cannot misreport a profile: the kernel uses agent-gateway's tier and prompt output, but takes group membership from its own lookup.
10. The kernel serves any peer that is allowed to connect to `kernel.sock`. That is members of `kbi-agents` and root. There is no UID range check. A peer with uid 0 is a root agent and has access to every server and every gated tool. A peer with the kernel's own UID also has access to every server (ADR-0018 decision 16).

### Admin operations are not MCP tools

11. Account and installation changes are not exposed as MCP tools on any system server. Root, whether a human or a root agent, makes them with the CLI. Agents may receive a read-only view of themselves through kernel meta-tools (proposal: own profile and visible namespaces).

### Immediate revocation

12. Kbi-apply notifies the kernel after it applies a change. It sends a one-way message on `/run/kbi/kernel-control.sock` (0600, owner `kbi-kernel`; the kernel requires SO_PEERCRED uid 0) naming the agent. On receipt the kernel re-resolves that agent's groups at once and:
    - closes the agent's sessions (ADR-0007) to servers it lost, failing their in-flight requests with a JSON-RPC error;
    - sends `notifications/tools/list_changed` (and the prompts and resources equivalents);
    - if exec was revoked, tells the agent's core-fs instance to terminate running `execute_command` processes, and fails pending `write_file` calls;
    - if the agent was removed, closes all its connections.

    Changes root makes outside the CLI produce no notification. They take effect at the next connection or when the `policy_cache_ttl_secs` fallback expires. `kbi agent refresh <name>` re-resolves on demand.
13. Agent removal: kbi-apply stops and disables the agent's core-fs instance and removes the user and memberships, following ADR-0011 for the home directory. Removing a server removes it from every agent record (the CLI updates them) before kbi-apply removes the `kbi-server-<name>` group.

### Account storage

14. Where `nss-systemd` is enabled for `passwd` and `group`, kbi-apply writes agent users, `kbi-server-*` groups and memberships as systemd JSON user records in `/etc/userdb/`. It then needs only `ReadWritePaths=/etc/userdb /etc/systemd/system /etc/kbi /var/lib/kbi`.
15. Where `nss-systemd` is not available, kbi-apply uses shadow-utils, and its unit includes `ReadWritePaths=/etc`. Platform install detects which applies and configures kbi-apply accordingly. It does not refuse to install.
16. The fixed platform accounts (`kbi-kernel`, `kbi-system`, `kbi-agents`, `kbi-exec`, `kbi-apply-units`) are created at install through `sysusers.d`.

## Consequences

- No MCP component can create accounts or grant memberships. A compromised agent-gateway, policy server or kernel cannot grant an agent servers, exec or platform groups.
- Root keeps every Linux mechanism for managing accounts, and KBI follows the result. Root agents are first-class.
- Revocation through the CLI takes effect on live sessions immediately. Manual changes take effect on the next connection, on refresh, or when the cache expires.
- Agent management through KBI is local and root-only. A non-root admin role is deferred.
- New files and sockets: `/etc/kbi/agents/`, `/run/kbi/apply-admin.sock`, `/run/kbi/kernel-control.sock`, and either `/etc/userdb/` entries or shadow-utils entries. Removed: `/run/kbi/apply-accounts.sock` and the `kbi-apply-accounts` group.
- Implementation phases change:
  - Phase 4 (kbi-apply) gains the admin socket, record application with both storage back ends, and kernel notification.
  - Phase 5 (agent connection) gains the kernel's own group lookup, the control socket, live revocation and root-agent handling.
  - The agent-gateway phase shrinks to read-only resolution.
  - The CLI phase gains the agent-record commands and `kbi agent refresh`.

## Alternatives considered

- **Keep agent-gateway able to request changes and add approval records for group and exec grants.** Rejected. It keeps a privileged channel from a non-root MCP server open with no benefit, since account changes are root-initiated.
- **Authenticate the admin on `kernel.sock` and let the CLI drive agent-gateway tools.** Rejected. Admin authority would sit inside the MCP data path, where a kernel routing bug becomes privilege escalation.
- **Enforce a fixed group shape for agents, refuse connections outside a UID range, or taint agents whose accounts differ from their records.** Rejected. Each limits what root can do or penalizes root's own changes, and none protects against a non-root component.
- **Require `nss-systemd` and refuse to install without it.** Rejected in favour of the shadow-utils fallback.

## Open items

- Interaction with audit finding D1: how agent processes come to run under an agent account, and how human-launched clients map to agents. Decision 10 serves any permitted peer, but per-agent core-fs instances exist only for accounts with agent records.
- The read-only self-view meta-tools in decision 11.

## Verification needed

- Confirm the userdb drop-in format and naming (`.user`, `.group`, `.membership`) for the target systemd version. Confirm that `nss-systemd` resolves these records for `getpwuid`, `getgrouplist` and systemd's `User=` and `SupplementaryGroups=`, and that new files are picked up without restarting a daemon.
- Confirm how running `execute_command` processes are terminated when exec is revoked without stopping the core-fs instance.
