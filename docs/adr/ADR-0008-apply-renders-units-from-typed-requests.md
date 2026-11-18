# ADR-0008: kbi-apply renders units from typed requests

Date: 2026-10-20
Status: Proposed
Superseded in part by: ADR-0020 (DynamicUser as a ring-floor element)
Amended by: ADR-0009 (d10); ADR-0010 (d3, d12); ADR-0020 (d1, d3); ADR-0028 (d1); ADR-0029 (d1, d8, d16); ADR-0030 (d2); ADR-0031 (d12, d13, d14); ADR-0032 (d1, d4)
Supersedes: ADR-0002 decisions 4 and 5 (staged unit text and the directive allow-list); architecture.md Revision 2 section 3.5 ("Handling of staged requests" and the unit-file validation rules) and the `[staging]` table of section 6.1
Amends: ADR-0002 decision 3 (kbi-apply verbs), ADR-0006 decision 2 (where unit generation lives), Revision 2 sections 2 (directory tree), 9 (filesystem layout) and 13 (Phase 3 and Phase 4)
Source: audit findings A2, B10 and D4 (kbi-audit-2026-10-20.md), plus the unit-file injection defect in Part 1.3

## Context

Under ADR-0002 and Revision 2:

1. The policy server renders complete `.service` and `.socket` files from ring templates.
2. It writes them into a staging directory.
3. Kbi-apply reads the staged text, checks it against a directive allow-list, the ring floors and the approval record, and installs it.

ADR-0002 assumes the policy server can be compromised. Kbi-apply must therefore prove that arbitrary text from a possibly hostile author is safe. Checking systemd unit syntax against an allow-list is the hard direction. The validator would have to model all of the following exactly as systemd does, for every supported systemd version:

- Command prefixes on every `Exec*` directive. `+` runs with full privileges outside the sandbox. `!`, `!!`, `@`, `-` and `:` each change execution semantics.
- Specifier expansion (`%`), which changes values after they were checked.
- Line continuations with a trailing backslash.
- Duplicate keys. Some directives keep the last value, some accumulate, and an empty assignment resets.
- Directives placed in the wrong section, which are ignored with a warning rather than rejected.
- Drop-ins and `.d` directories that modify the unit after validation.
- Directives added or changed in new systemd releases.

A single difference between the validator's parsing and systemd's breaks the boundary.

The existing code already has the vulnerability this design must prevent. `servers/policy/src/unit_gen.rs` substitutes manifest fields into templates with plain string replacement. The fields include `name`, `version`, `runtime.entry`, capabilities, destinations, extra paths and syscall extras. A Ring 2 manifest whose `runtime.entry` contains a newline followed by `ExecStartPre=+/bin/sh -c '...'` puts a root-privileged command into the unit. Revision 2 keeps the template engine in policy, so the hole remains, now behind a validator that has to catch it.

Two related defects:

- Requests reach kbi-apply through both staging directories and sockets (B10). The staging path forces the symlink, regular-file and TOCTOU defences that section 3.5 describes.
- Nothing prevents a manifest from requesting Ring 0 (D4). The README says Ring 0 is not installable from external packages, but nothing enforces this, and nothing records who decided otherwise.

Root may also customize KBI units, for example with drop-ins or by editing a generated file. That is normal systemd practice. KBI must not interfere with it or penalize it: root is root.

## Decision

The policy server decides what a server needs. Kbi-apply decides how that becomes a unit. No caller-supplied text is ever copied into a unit file.

### Typed unit requests

1. Policy submits a structured unit request, defined by `spec/apply-request-schema.json`. Every part of a server unit that may vary is a typed field:

   | Field | Form and constraints |
   |---|---|
   | `server` | Server name grammar (ADR-0011) |
   | `ring` | 0, 1 or 2. Ring 0 is accepted only when root granted Ring 0 in the server's approval record; a manifest alone cannot request it. Shipped Ring 0 system servers remain static files installed with the platform. |
   | `package` | `{version, digest}`, which must match the installed package and the approval record |
   | `transport` | `socket`, `stdio`, `http-local` or `http-remote` |
   | `entry` | Relative path that resolves to a regular file inside the package directory |
   | `args` | List of strings |
   | `env` | Non-secret key and value pairs. Keys match `[A-Z_][A-Z0-9_]*`. A compiled-in denylist applies (`LD_*`, `PATH`, `HOME`, `NOTIFY_SOCKET`, `LISTEN_*`, `CREDENTIALS_DIRECTORY`, `SYSTEMD_*` and similar). |
   | `credentials` | Credential names only. Values remain root-only (ADR-0005). |
   | `network` | `none`, `direct{ranges, ports}` or `proxied{hosts}` |
   | `paths` | `read_only[]` and `read_write[]`. Absolute and normalized, with no `..` and no symlink components. Bounded only by the approval record, or by the agent record for core-fs requests. |
   | `limits` | Memory, tasks and CPU as bounded integers |
   | `syscalls` | Additional syscall groups from a closed, compiled-in set |
   | `capabilities` | From a closed set; Ring 1 only |
   | `sessions` | Session cap (ADR-0007) |

2. Kbi-apply parses requests strictly. It rejects unknown fields, limits a request to 64 KiB (proposal), and refuses control characters in every string field. Each field is then checked against its own grammar.
3. The same approach covers the other unit-shaped outputs kbi-apply produces: socket units, the per-agent core-fs path-grant drop-ins (ADR-0003), and egress instance units (ADR-0005). Each has its own typed request, and none accepts unit text.

### Checking against the ring floor and approval record

4. Every field is compared with the compiled-in ring floor and with the server's approval record, or, for per-agent core-fs requests, with the agent record (ADR-0009). A request that exceeds either is rejected in full, with reasons, and is never clamped. A misconfiguration therefore fails visibly instead of producing a unit that differs from what policy believes it installed.
5. The package digest in the request must equal the digest recorded in the approval record. An approval therefore applies to the package the admin approved, not to a later one with the same name.

### Rendering

6. Ring templates are compiled into the kbi-apply binary. `unit_gen.rs` and the template files move from the policy server to the apply crate. Policy keeps manifest parsing, ring resolution, request construction and sampling profile generation.
7. The renderer emits directives from code. Each template determines which directives exist and in which section. Fields can only supply values to directives the template already contains, so no caller can add a directive. The directive allow-list from ADR-0002 is removed; ring floors are enforced by the templates together with the field checks in decision 4.
8. Every value passes through an encoder specific to its directive:
   - Command lines use systemd's quoting rules, with `%` written as `%%` and `$` as `$$`.
   - `Environment=` values are quoted.
   - Path values are re-checked against the path grammar immediately before emission.
   - Integer and enumerated values are formatted from their typed form.
9. `ExecStart` always names either the package's entry file or a platform helper (`kbi-shim`), and never carries a prefix. Templates contain no other `Exec*` directives unless the template itself defines them with fixed content.

### Request channel

10. Requests travel only over the kbi-apply sockets. The staging directories are removed, along with the `[staging]` table in apply.toml and the staging modules in the policy server and agent-gateway.
11. Messages are length-prefixed and bounded. The caller is identified by SO_PEERCRED, and which socket the request arrived on determines which request types are allowed. Kbi-apply replies synchronously with acceptance, or with rejection and a list of reasons.

### Ownership of outputs

12. For each server, kbi-apply stores the accepted request in canonical form, together with a hash of every file it wrote, under `/var/lib/kbi/apply/` (root, 0700).
13. Files are written atomically: a temporary file in the destination directory opened with `O_NOFOLLOW` and exclusive creation, `fsync`, then rename. `daemon-reload` follows.
14. Generated files are regenerated, following the usual convention for generated files. If a file's current hash differs from the recorded one because root edited it, kbi-apply saves the edited file as `<file>.kbi-saved-<timestamp>` beside it, overwrites it, and logs both. Root's lasting customizations belong in drop-ins, which kbi-apply never touches (decision 18). Kbi-apply deletes only paths it has recorded.
15. Because accepted requests are stored, kbi-apply can re-render every installed unit after a platform upgrade that changes templates (a `rerender` verb, invoked by the platform's upgrade step). Template fixes, including security fixes, therefore reach servers that were already installed. Each request is re-checked against the current ring floors during re-rendering. If a request no longer passes, kbi-apply leaves that server's existing unit in place and reports the failure to the admin with the reasons, so the admin can update the approval or the server.

### Checking the rendered output

16. Before installing, kbi-apply runs `systemd-analyze verify` on the rendered units against the installed tree. Any error blocks the install. Kbi-apply does not filter "not executable" warnings: the package and helpers are in place at that point, so such a warning indicates a real problem.
17. CI covers the renderer with:
    - golden-file tests per ring and transport;
    - a round-trip test that parses each rendered unit and asserts the exact set of directives and values;
    - fuzzing of every request field with hostile values: newlines, `%`, `$`, backslashes, quotes, command prefixes, non-UTF-8 input and over-long strings.

### Root's customizations

18. Kbi-apply writes, replaces and removes only the files it generated. It never reads, modifies, removes or reacts to drop-ins it did not write, in any of systemd's drop-in locations (unit-specific, name-prefix such as `kbi-mcp-.service.d/`, or type-wide such as `service.d/`). Servers affected by such drop-ins run normally, and the kernel routes to them normally.
19. For visibility only, `kbi server show <name> --effective` displays the unit's merged effective properties as the systemd manager reports them. It lists every drop-in that applies and marks the properties whose effective value differs from what kbi-apply rendered. `kbi doctor` includes the same information. Neither command changes anything.

## Consequences

- A compromised or buggy policy server can at most submit a request that is within its ring floor and approval record. It cannot introduce directives, prefixes, specifiers or extra lines, because it never supplies text that becomes unit syntax.
- The unit-file injection in `unit_gen.rs` is removed by construction rather than by patching it in place.
- The staging TOCTOU surface is removed.
- New server needs, such as a device node, another mount type or a new sandbox directive, require a schema extension and a kbi-apply release. This is intended, but it slows adding unusual servers.
- Kbi-apply grows a renderer. It still has no JSON-RPC and no network code, but it is a larger audit and fuzzing target. The parser-validator it replaces would have been larger and harder to get right.
- Root keeps full control of KBI units through standard systemd mechanisms. The sandbox guarantees in this ADR are guarantees against non-root components, not against root.
- The approval record gains `package.digest`, and may grant Ring 0.
- Implementation phases change. Phase 4 (kbi-apply) gains the renderer, the typed request schemas and the re-render verb. The CLI phase gains `kbi server show --effective`. Phase 3 (the policy server) loses unit generation and staging, and gains request construction and submission over the socket.

## Alternatives considered

- **Keep policy rendering units and harden the validator.** Rejected; see Context. It is the harder direction and must follow systemd's parser indefinitely.
- **Clamp over-limit requests to the approved values.** Rejected. The installed unit would differ from what policy believes it installed, and the misconfiguration would be hidden.
- **Transient units through the systemd manager with typed properties.** This is structured, like the chosen design, but transient units do not survive reboot, pair poorly with socket activation, and are harder to inspect. Still deferred, as in ADR-0002.
- **Taint or refuse servers affected by drop-ins that weaken the sandbox, or by edited generated files.** Rejected. Drop-ins and edits can only be written by root, and root is root. Refusing or tainting would penalize normal systemd customization and gives no protection against any non-root component.
- **Refuse to overwrite edited generated files.** Rejected. It would block regeneration and template fixes because of a root edit. Saving the edit and regenerating follows the convention for generated files.
- **Never accept Ring 0 for packages.** Rejected. The choice belongs to root. Requiring it to be granted explicitly in the approval record is enough to stop a manifest from claiming it.

## Verification needed

- Confirm that the manager's `DropInPaths` property and its unit properties are enough for `kbi server show --effective` to display merged values and mark differences, in particular `SystemCallFilter`, the `Exec*` flag encoding and the IP address lists.
- Confirm systemd's quoting and escaping rules for `ExecStart` and `Environment` on the target version, including `$` and `%` handling, and that the encoders in decision 8 round-trip through `systemctl show`.
- Confirm that `systemd-analyze verify` can run inside kbi-apply's sandbox (`PrivateNetwork`, `ProtectSystem=strict`) against the live unit directory without extra privileges.
