# ADR-0011: Socket layout, server name uniqueness, and agents as ordinary Linux accounts

Date: 2026-10-21
Status: Proposed
Amended by: ADR-0014 (d6); ADR-0016 (d1); ADR-0020 (d1)
Supersedes: The `socket_pattern` setting in architecture.md Revision 2 section 6 (`[per_agent]`); the socket paths in Revision 2 sections 3.4, 3.6, 3.7 and 9; the fixed `agent-<name>` user naming in Revision 2 sections 3.6 and 8.3; the `agent_uid_min` and `agent_uid_max` settings in section 6.1
Amends: ADR-0003 decision 1 (per-agent socket naming and the user an instance runs as), ADR-0004 decision 2 (server name grammar, now in a shared crate), ADR-0005 decision 7 (egress socket location), ADR-0009 decisions 2, 6 and 13 (agent identity, allocation, add and remove)
Source: audit finding A5 (kbi-audit-2026-10-20.md)

## Context

Server names come from package manifests, which are written by untrusted package authors. They are turned into socket paths and wire prefixes. Two derivations allow a package to impersonate a component.

**Shared socket directory.** Installed servers, system servers and per-agent core-fs instances all listen in `/run/kbi/servers/`. A package named `policy`, `registry`, `sampling` or `agent-gw` gets the same socket path as that system server. A package named `core-fs-alice` gets the same path as agent alice's core-fs socket under the pattern `/run/kbi/servers/{server}-{agent}.sock`. Whichever socket unit binds first owns the path. If the package wins, the kernel sends a system server's traffic, or alice's file writes and commands, to the package. The pattern is also ambiguous on its own: server `core-fs` with agent `a-b` maps to the same path as server `core-fs-a` with agent `b`.

**Wire prefix.** The kernel routes on server name. A package named `core-fs` produces the same wire names as the Tier 1 builtins (`core-fs__read_file`).

Separately, Revision 2 treats agent naming as a KBI scheme. Agents are users named `agent-<name>` with UIDs from a KBI range, and the agent name has no defined grammar. KBI is an agent-first base for a Linux desktop, and an agent is a Linux account that root has made an agent. Naming, allocation, and adding and removing agents should therefore behave as they do for any Linux account.

## Decision

### Socket layout

1. Each kind of component listens in its own directory:

   | Socket | Path |
   |---|---|
   | System servers | `/run/kbi/system/<name>.sock` |
   | Installed servers | `/run/kbi/servers/<name>.sock` |
   | Per-agent core-fs | `/run/kbi/agents/<user>/core-fs.sock` |
   | Server egress proxy | `/run/kbi/egress/servers/<server>.sock`, unit `kbi-egress@<server>` |
   | Agent egress proxy (if adopted for audit finding A7) | `/run/kbi/egress/agents/<user>.sock`, separate template unit |

   No server name can produce a path in another component's directory.
2. `socket_pattern` is removed from kernel.toml. Socket paths are fixed by the platform.

### Server names

3. Server names keep the ADR-0004 grammar: lowercase letters and digits with single internal hyphens, starting with a letter. Underscores are excluded because the wire separator is a double underscore. The 20-character limit is tied to the wire-name length budget and is revisited with audit findings C1 to C3.
4. Server names are unique, as usernames are. The shipped servers occupy five names: `policy`, `registry`, `sampling`, `agent-gw` and `core-fs`. Installing a package under a name that is already taken, by a shipped server or by an installed one, fails, as `useradd` fails for an existing name. No other names are reserved.
5. One server instance per package. Installing the same package more than once under different names is not supported.

### Agents are ordinary Linux accounts

6. `kbi agent add <user>` makes a Linux account an agent:
   - If the account does not exist, KBI creates it as `useradd` would.
   - If it exists, KBI adopts it: the account is added to `kbi-agents` and an agent record is created.

   Root may choose any account, including a dedicated account, its own login account, or root itself. No `agent-` prefix is required. The agent record (ADR-0009) is named after the username.
7. KBI defines no agent name grammar. A username is acceptable if the system accepts it as a username and systemd accepts it for `User=`, because the agent's core-fs instance runs as that user.
8. UIDs and GIDs for accounts KBI creates, and GIDs for `kbi-server-*` groups, are allocated by the system as `useradd` and `groupadd` allocate them: the next free ID in the ranges from `login.defs`, or the userdb equivalent. KBI keeps no ID range of its own, and freed IDs may be reused.
9. Removing an agent reverses how it was added:
   - If `kbi agent add` created the account, `kbi agent remove` deletes it as `userdel` does, keeping the home directory unless `--purge` is given, which is equivalent to `userdel -r`.
   - If `kbi agent add` adopted an existing account, `kbi agent remove` removes only KBI's memberships, core-fs instance and agent record. The account itself remains.

   The agent record notes whether KBI created the account.
10. When KBI creates an account whose home directory already exists, it behaves as `useradd` does: it warns, copies no skeleton files and leaves existing ownership unchanged.
11. Per-agent units are instantiated with the username as the instance (`kbi-core-fs@<user>`) and run with `User=%i`.

### Templates

12. Unit templates use `%i`, never `%I`, because `%I` unescapes `-` to `/`. A CI check enforces this.

### Shared implementation

13. A `kbi-names` crate implements the server-name grammar, the shipped-name list and the username acceptance check. The CLI, kbi-apply, kernel, registry, policy and agent-gateway all use it.

## Consequences

- No package can take over a system server's or an agent's socket. The protection comes from the directory layout, not from a list of reserved words.
- Any Linux account root chooses can be an agent, which also gives audit finding D1 a direction: a human's own login account can be adopted as an agent.
- Shipped unit files, kernel.toml, apply.toml, the tmpfiles configuration and the filesystem layout (Revision 2 section 9) change to the new socket directories and to username-keyed per-agent instances.
- Revision 2 examples using `agent-claude-work` style names become plain usernames.

## Alternatives considered

- **A reserved-name list with a shared socket directory.** Rejected. The list must anticipate every derived name, and the `{server}-{agent}` pattern stays ambiguous.
- **A KBI-managed agent namespace (`agent-<name>`, KBI grammar, KBI UID range).** Rejected. It departs from how Linux accounts work and stops root from making existing accounts into agents.
- **Installing a package under an arbitrary name (`kbi install --as`).** Not adopted. There is no current need to run more than one instance of the same server.

## Verification needed

- Confirm systemd's username acceptance rules for `User=` on the target version, for decision 7.
- Confirm that tmpfiles, or the socket units' `ListenStream=`, can create `/run/kbi/system`, `/run/kbi/agents/<user>` and `/run/kbi/egress/{servers,agents}` with modes that let the kernel connect.
- Confirm core-fs behaviour when it runs as an adopted account that has a login shell and an existing home directory. The sandbox from ADR-0003 must still apply.
