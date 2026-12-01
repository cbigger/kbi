# ADR-0010: Single-writer file ownership, package installation, and server lifecycle flows

Date: 2026-10-21
Status: Proposed
Amended by: ADR-0015 (d12, d14); ADR-0016 (d3, d6); ADR-0019 (d3); ADR-0020 (d3, d16); ADR-0021 (d3, d9, d12); ADR-0022 (d3); ADR-0023 (d18); ADR-0027 (d3, d6, d7); ADR-0029 (d3, d10, d14); ADR-0043 (d7 to d10); ADR-0044 (d9)
Supersedes: The package install, update and uninstall behaviour of the registry server (`servers/registry/src/repository.rs` and the `install`, `uninstall` and `update` tools); architecture.md Revision 2 section 5 opening paragraph (who writes sampling profiles), the `/etc/kbi/servers/` and `/etc/systemd/system/` entries of section 9, and step 10 of section 10 (profiles loaded only at startup)
Amends: ADR-0002 decision 6 (approval record contents), ADR-0005 decisions 7 and 10 (egress allow-list and credential sources), ADR-0006 decisions 5 and 6, ADR-0008 decisions 3 and 12, ADR-0009 decision 11; Revision 2 sections 2, 3.7 to 3.10, 7, 9, 12 and 13
Source: audit findings A4 and B7, and the registry path-traversal defect in Part 1.3 (kbi-audit-2026-10-20.md)

## Context

Revision 2 says kbi-apply is the only writer of units, packages, users and groups. ADR-0008 and ADR-0009 settle units and accounts. Several other files that determine what a server may do still have no defined writer, request path or check.

**Packages.** The registry installs packages today. It copies a source directory named in an MCP tool call into its own state, using `packages_dir.join(name)` followed by `remove_dir_all` with an unvalidated name, which allows path traversal. Revision 2 says packages are root-owned and installed by kbi-apply, but gives the registry no channel to kbi-apply. Nothing defines how a package tree, which is attacker-supplied content, is treated when root places it on disk. It may contain:

- symlinks out of the tree;
- setuid or setgid bits, device nodes, FIFOs and hardlinks;
- unbounded sizes or file counts.

Nothing binds an installed package to what the admin approved. An approval for a server name covers any later binary installed under that name.

**Sampling profiles.** `/etc/kbi/sampling/<name>.json` enables sampling and sets its limits, so it is as security-relevant as the unit. Revision 2 says policy generates profiles, but policy cannot write `/etc`, and kbi-apply has no verb for them. `kbi sampling enable` has no defined effect on any file, and the kernel loads profiles only at startup.

**Per-server files in `/etc/kbi/servers/`.** This one directory holds three kinds of file, none with a writer:

- admin-entered config values, including secrets (`<name>.conf`);
- shim configuration, which includes the remote URL and therefore decides where traffic goes (`<name>.shim.toml`);
- the egress allow-list (`<name>.egress.toml`), which must derive from the approval record and never from policy.

The directory is `0750 root:kbi-system`, so the kernel can read every secret (B7).

**Other gaps.**

- `kbi-server-<name>` groups are created and removed at install and uninstall without a defined request path.
- `tiers.yaml` declares the gate that restricts `write_file` and `execute_command` to `kbi-exec`. Editing the file removes the gate.
- The end-to-end install, update and uninstall flows are not written down. ADR-0009 removes admin operations from `kernel.sock`, so the previous assumption that the CLI calls registry tools through the kernel no longer holds.

## Decision

### Single-writer rule

1. Every security-relevant file has exactly one writer:
   - Admin-authored inputs are written by the root CLI. These are approval records, agent records, config values, credentials and tier placement.
   - Derived outputs are written by kbi-apply. These are units, packages, sampling profiles, shim and egress configuration, and `kbi-server-*` groups. Kbi-apply builds each derived output from a typed request, checks it against the approval record and ring floor, and records its hash. If root has edited a generated file, kbi-apply saves the edit and regenerates the file (ADR-0008 decisions 12 to 14).
   - MCP servers (policy, registry, sampling, agent-gateway) write only inside their own StateDirectory.
2. No directory has two writers. Admin-authored and generated per-server files live in separate trees.
3. The ownership table:

   | File | Writer | Source of truth | Check | Readers |
   |---|---|---|---|---|
   | `/etc/kbi/approvals/<name>.yaml` (0600 root) | CLI | admin | none | kbi-apply |
   | `/etc/kbi/agents/<name>.toml` (0600 root) | CLI | admin | ADR-0009 | kbi-apply |
   | `/etc/kbi/config/<name>/config` (0600 root) | CLI | admin; keys declared in manifest | key grammar; required keys present | server via LoadCredential |
   | `/etc/kbi/credentials/<name>/*` (0600 root) | CLI (`kbi server auth`) | admin consent flow | none | server or shim via LoadCredential |
   | `/etc/kbi/tiers.yaml` (0644 root) | CLI (`kbi tier`) | admin | placement only (decision 18) | kernel |
   | `/var/lib/kbi/packages/<name>/<digest>/` (root, 0755 dirs, 0644 or 0755 files) | kbi-apply | package archive | digest equals approval digest; hostile-tree rules | server (read-only mount) |
   | `/etc/systemd/system/kbi-mcp-<name>.*` and kbi-apply drop-ins | kbi-apply | typed unit request | ring floor and approval (ADR-0008) | systemd |
   | `/etc/systemd/system/kbi-core-fs@<user>.service.d/` kbi-apply drop-in | kbi-apply | agent record | ring floor for core-fs and agent record | systemd |
   | `/etc/kbi/generated/servers/<name>/shim.toml` (0600 root) | kbi-apply | typed unit request, transport fields | remote URL host and port in approved hosts | shim via LoadCredential |
   | `/etc/kbi/generated/servers/<name>/egress.toml` (0600 root) | kbi-apply | request hosts, which must be a subset of approval hosts | ring floor and approval | `kbi-egress@<name>` via LoadCredential |
   | `/etc/kbi/sampling/<name>.json` (0640 root:kbi-kernel) | kbi-apply | typed profile request from policy | within approval's sampling and elicitation scope; Ring 2 disabled unless approval overrides | kernel |
   | `kbi-server-<name>` group (userdb) | kbi-apply | server install and uninstall | name grammar | kernel, agent-gateway |
   | `/var/lib/kbi/apply/` (0700 root) | kbi-apply | accepted requests and hashes | none | kbi-apply |
   | `/var/lib/kbi/quarantine/<digest>/` (0700 root) | kbi-apply | staged archive | hostile-tree rules | registry, read-only (decision 12) |

4. `/etc/kbi/servers/` is removed. Secrets are root-only (0600 inside 0700 directories) and reach a server only through LoadCredential, which PID 1 reads as root. The kernel cannot read them, which fixes B7.
5. `kbi doctor` reports, for every row of the table, the owner, the mode and, for kbi-apply outputs, whether the file still matches its recorded hash. These checks are informational and change nothing. The table is kept as a machine-readable file in `spec/` so doctor and the CI tests share one definition.

### Approval record contents

6. The approval record gains:
   - `package.digest`, the SHA-256 of the canonical archive;
   - `package.version`;
   - the elicitation scope (ADR-0007 decision 21);
   - `max_sessions` and `forward_roots` (ADR-0007);
   - an optional Ring 0 grant (ADR-0008 decision 1).

### Package format and handling

7. Kbi-apply accepts packages only as uncompressed POSIX tar (ustar or pax) archives. The CLI accepts compressed archives and decompresses them before handing over the stream. Kbi-apply performs no decompression and parses no YAML.
8. The CLI passes the archive to kbi-apply as an open file descriptor over the admin socket (SCM_RIGHTS), never as a path. Kbi-apply computes the SHA-256 digest while reading.
9. Kbi-apply unpacks into `/var/lib/kbi/quarantine/<digest>/`, which no unit references, using a strict parser:
   - Accepted entries: regular files, directories, and relative symlinks whose target, resolved lexically from the link's directory, stays inside the package tree.
   - Rejected entries: absolute symlinks, symlinks that leave the tree, hardlinks, device nodes, FIFOs, sockets, and any path with `..` components, absolute paths or non-UTF-8 bytes. One rejected entry rejects the whole archive.
   - Setuid, setgid and sticky bits are stripped. Modes are normalized to 0644 for files, 0755 for files with any execute bit, and 0755 for directories. Ownership is root:root.
   - Limits (proposals): total unpacked size 1 GiB, 100 000 entries, path length 255 bytes, directory depth 32. Exceeding any limit rejects the archive.
   - Every file is created with `openat` relative to an open directory descriptor, using `O_NOFOLLOW`, `O_EXCL` and `O_CREAT`. Paths are never assembled as strings.
10. A staged quarantine entry becomes an installed package only through an atomic rename to `/var/lib/kbi/packages/<name>/<digest>/` on the same filesystem. This happens only when the approval record for `<name>` names that digest. Quarantine entries not installed within a timeout (proposal: 24 hours) are removed.
11. Units reference the digest directory directly. There is no `current` symlink. An update installs the new digest beside the old one, re-renders the unit, and restarts the service. The old directory is then removed. A failed update leaves the previous version installed and running.

### Registry role

12. The registry no longer installs, updates or removes anything. Its `install`, `uninstall` and `update` tools, and the copy and delete code in `repository.rs`, are removed, which also removes the path-traversal defect. The registry:
    - parses and validates manifests from quarantine, through a read-only mount of `/var/lib/kbi/quarantine`;
    - stores manifest and listing snapshots in its own state;
    - serves the read-only catalog (`search`, `get_manifest`, `list_installed`, and skills for `read_skill`).

    Unprivileged code therefore parses untrusted YAML.

### Admin CLI access to system servers

13. The root CLI may connect directly to system-server sockets as an MCP client: root can open sockets that are 0660 `root:kbi-system`. It uses this only for the steps in decisions 14 to 17. This is consistent with ADR-0009 decision 11: admin operations do not pass through `kernel.sock`.

### Server lifecycle flows

14. Install (`kbi install <archive> [--trust=ringN]`):
    1. CLI to kbi-apply, admin socket: stage the archive. Kbi-apply returns the digest.
    2. CLI to registry, direct socket: validate the manifest in quarantine. The registry returns the requested privileges: ring, transport, network mode and hosts, paths, capabilities, sampling and elicitation scope, and config keys.
    3. The admin reviews and approves. The CLI writes the approval record, including the digest, and the config values.
    4. CLI to kbi-apply: install package `<name>` at `<digest>`.
    5. CLI to policy, direct socket: build requests for `<name>`. Policy submits the typed unit request and the typed sampling profile request on the units socket. Kbi-apply then:
       - checks both against the ring floor and the approval record;
       - renders and verifies the outputs (ADR-0008);
       - writes the units, generated shim and egress files, and sampling profile;
       - creates the `kbi-server-<name>` group;
       - enables the socket.
    6. Kbi-apply to kernel, control socket (ADR-0009 decision 12): server added. The kernel loads the sampling profile and the registry's listing snapshot.
15. Update (`kbi update <name> <archive>`) follows the install steps. Every new digest requires a new approval. The CLI shows the difference in requested privileges against the current approval. If nothing widens, one confirmation suffices; if anything widens, the admin approves each widened item. The new digest is never approved automatically.
16. Uninstall (`kbi uninstall <name>`):
    1. The CLI removes the server from every agent record, and kbi-apply reconciles those agents (ADR-0009 decision 13).
    2. Kbi-apply stops and disables the units, then removes them along with the generated files, sampling profile, `kbi-server-<name>` group and package directories.
    3. The CLI moves the approval record and config to `/etc/kbi/archive/<name>/<timestamp>/` (0700 root).
    4. Kbi-apply notifies the kernel. The registry is told to drop its snapshot.
17. Changes to sampling and elicitation (`kbi sampling enable`, and scope changes) edit the approval record. The CLI then asks policy to resubmit the profile request. Kbi-apply checks it, writes the profile and notifies the kernel. The kernel reloads profiles on notification and no longer reads them only at startup. If notification fails, the kernel keeps the previous profile, and `kbi doctor` reports the mismatch.

### Tiers

18. The gate restricting core-fs `write_file` and `execute_command` to agents with exec is compiled into the kernel and cannot be changed by `tiers.yaml`. `tiers.yaml` controls only placement: which servers are Tier 1 and which are Tier 2, and per-agent promotions. A `tier1_gated` section, if present, may add gates for other tools but cannot remove the compiled-in one.

## Consequences

- Every security-relevant file has one writer, one source of truth and one check, and doctor can verify all of them.
- An approval binds to package content, not just a name.
- Root never parses YAML or decompresses archives. Its exposure to package content is limited to a strict tar reader and directory-relative file creation, which should be fuzzed together with the renderer from ADR-0008.
- Packages that rely on hardlinks, absolute symlinks or special files cannot be installed without repackaging.
- Install has more steps across the CLI, kbi-apply, registry and policy. Each step has one owner and can be audited separately.
- Package provenance is out of scope: admins supply local archives, with no remote registries and no signature verification.
- The filesystem layout changes. New: `/etc/kbi/config/`, `/etc/kbi/generated/`, `/etc/kbi/archive/`, `/var/lib/kbi/quarantine/` and `/var/lib/kbi/apply/`. Removed: `/etc/kbi/servers/`. Packages move to per-digest directories.
- Implementation phases change. Phase 4 (kbi-apply) gains the strict tar reader, quarantine, digest-bound install and profile writing. The registry phase loses installation and gains quarantine validation. The CLI phase gains the flows in decisions 14 to 17. The kernel gains live profile reload on notification.

## Alternatives considered

- **The registry copies packages and kbi-apply validates the copied tree.** Rejected. Root would check a tree that an unprivileged writer controls, which is the TOCTOU problem ADR-0008 removed for units.
- **Policy writes sampling profiles into its own state for the kernel to read.** Rejected. A security-relevant file would sit under a Ring 0 MCP server's control with no approval check.
- **Keep one `/etc/kbi/servers/` directory with per-file ownership rules.** Rejected. Mixed writers in one directory are hard to audit, and B7 would remain.
- **Ban symlinks inside packages.** Rejected. Common Node and Python package layouts use relative symlinks, and contained relative links carry no additional risk under the read-only mount.
- **Approve updates automatically when requested privileges are unchanged.** Rejected. The admin should see that a new binary is being installed, even when its privileges match.
- **Have kbi-apply accept compressed archives.** Rejected. Decompression is unnecessary attack surface in the root helper.

## Verification needed

- Confirm that LoadCredential reads source files as root, so 0600 root files in 0700 directories work for DynamicUser services, on the target systemd version.
- Confirm that `/var/lib/kbi/quarantine` and `/var/lib/kbi/packages` are on the same filesystem in the default layout, so decision 10's rename is atomic. Platform install should check this.
- Confirm that representative Node (npm) and Python (venv) server packages unpack under the rules in decision 9, in particular symlink layouts and file counts. Adjust the limits from measurements.
- Confirm that the registry can read the quarantine tree through a read-only mount while running as a DynamicUser with `ProtectSystem=strict`.
