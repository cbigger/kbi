# ADR-0029: Decisions made while implementing Phase 4a section 4 (rendering)

Date: 2026-11-17
Status: Proposed
Amends: ADR-0008 d1 (the `entry` grammar), d8 (the encoders), d16 (what output blocks an install); ADR-0010 d3 (the config file exists for every server), d10 (package directories are named by the digest's hex part), d14 (the CLI writes a config file at every install); ADR-0012 d1 (the runtime directory of a per-agent instance); architecture.md Revision 3 sections 2, 3.4, 3.7 to 3.9, 3.11, 4.1, 10.3 to 10.5, 11 and 15
Source: the scope check and implementation of Phase 4a section 4 (docs/plans/phase-4-plan.md, section 4 decisions log), with tests against systemd 257 on Debian 13

## Context

Section 4 built kbi-apply's renderer: the compiled-in templates, the per-directive encoders, profile writing and verification before install (ADR-0008 d6 to d9, d16, d17). The ADRs and architecture.md left a number of points open, and testing against systemd found two places where the documented behaviour could not work as written. Some decisions were made by root during the scope check; others were made while building and reported to root. Root has asked that every one of them be recorded as an ADR.

Two related decisions are recorded elsewhere:
- path grants beneath hidden directories, and capabilities at Ring 0, in ADR-0028;
- direct-mode ports, which units cannot enforce, in `docs/notes/firewall-and-direct-mode-ports.md`. That note is deliberately not an ADR (root's decision): it describes a gap and a direction for a later firewall component, and decides nothing.

## Decision

### Inputs the renderer relies on

1. **Every installed server has a config file** (root). Every server unit loads `LoadCredential=config:/etc/kbi/config/<server>/config` and sets `KBI_CONFIG=%d/config`. The CLI writes the file at every install, empty when the package declares no config keys. Until the CLI does so (Phase 7), root creates it, for example with `touch`. Tested on systemd 257: an empty credential file works, and a missing one stops the unit with `status=243/CREDENTIALS`. The unit request gains no field for this.
2. **Package directories are named by the digest's hex part** (root): `/var/lib/kbi/packages/<server>/<hex>/`, without `sha256:`. A `:` would be read as the source and destination separator in `BindReadOnlyPaths=` and `BindPaths=`. The request and approval keep the full `sha256:<hex>` form. The quarantine directory's name is decided with packages, in Phase 4a section 5.
3. **A package `entry` contains no `\`, `"` or `'`** (made while building). systemd 257 refuses these characters in an executable path whatever the quoting ("Executable path contains special characters", a fatal unit error), as the round-trip test against systemd showed. The `entry` grammar excludes them, so such a request is rejected with a plain reason. The encoder refuses them too.

### Templates

4. **The Ring 0 package template** (root) has the identity floor of every server (ADR-0020 d6, ADR-0028 d2) and the network block, and no `SystemCallFilter=`, since Ring 1 is the ring that adds a syscall filter (architecture.md 3.4). `SystemCallErrorNumber=EPERM` stays, as in every server template (ADR-0012 d4).
5. **Syscall filters** (root, on the detail below). Rings 1 and 2 allow `@system-service`. Ring 1 then denies `@mount @reboot @swap @raw-io @clock @cpu-emulation @debug @obsolete @privileged`. Ring 2 denies the same groups and `@resources`, as architecture.md 3.9 shows.
   - `@privileged` is denied at both rings, for shared and per-agent servers alike. `bind()` is not in it, so `CAP_NET_BIND_SERVICE` is unaffected.
   - `@network-io` is not listed, because `@system-service` already includes it (checked with `systemd-analyze syscall-filter`).
   - The set of additional syscall groups a request may name stays empty (root).
6. **Per-agent template pairs** (root; the detail made while building). `kbi-mcp-<server>@.socket` and `@.service` are rendered from `per-agent-unit` requests:
   - per-instance state in `StateDirectory=kbi/per-agent/<server>/%i`, with `StateDirectoryMode=0700`;
   - in proxied mode, each instance's runtime directory is `kbi-mcp-<server>@%i`, with the server's egress socket bound in as `/run/kbi-mcp-<server>@%i/egress.sock`. Instances run as different users, so they cannot share one directory. A `-` separator would collide: server `notes` for agent `alice`, and a shared server named `notes-alice`, would both use `/run/kbi-mcp-notes-alice`. `@` appears in no server name. systemd accepts it (`systemd-analyze verify`).
7. **Fixed values in every template** (made while building):
   - `MemoryHigh=` is three quarters of the memory limit, as in every example;
   - `RestartSec=3` at Rings 0 and 1, and 5 at Ring 2;
   - at Ring 2 only: `StartLimitIntervalSec=60` and `StartLimitBurst=3` in `[Unit]`, and `LimitNOFILE=256`;
   - `PrivateDevices=yes` and `PrivateMounts=yes` at every ring;
   - `RestrictAddressFamilies=AF_UNIX` with no network, and `AF_UNIX AF_INET AF_INET6` in direct and proxied mode;
   - `IPAddressAllow=` is never written empty, because an empty assignment resets the list;
   - at Ring 2, a path grant beneath `/root` is covered by `ProtectHome=tmpfs`, which already makes `/root` an empty read-only tmpfs (ADR-0028 d2), so `/root` only leaves `InaccessiblePaths=`, and no second tmpfs is mounted there;
   - descriptions are `KBI MCP Server: <server>`, with `, agent %i` for per-agent units. The ring, transport, network mode, version and digest are in the header comment and `KBI_RING`;
   - unit files are 0644. A per-agent socket has `DirectoryMode=0755`, like core-fs.

### Encoders

8. **How values are written** (made while building; refines ADR-0008 d8).
   - Directive names are compile-time constants in the templates. A value reaches a unit only through an encoder.
   - Command-line words, `Environment=` assignments and bind paths are always double-quoted, with `\` and `"` escaped and `%` written as `%%`. `$` is written as `$$` on command lines only, since `Environment=` does not expand it. In bind paths, `:` is written as `\:`.
   - A control character is refused, never written.
   - Paths are re-checked against the path grammar before they are written.
   - Template text, made from constants and validated names, is checked again: it may hold only plain characters, and `%` only as `%i` or `%d`.
   - Address ranges are re-parsed and written in canonical form. Sizes take a `K`, `M`, `G` or `T` suffix when exact.

   Verified against systemd 257's own parser: 20 hostile values, quotes, backslashes, `%`, `$`, `;`, `\;`, command prefixes and a 4,096-byte string among them, were read back over D-Bus exactly as given, in arguments, environment and bind paths.

### Verification

9. **What blocks an install** (made while building; refines ADR-0008 d16). The rendered units are staged in a new directory under kbi-apply's private `/tmp`. `systemd-analyze verify --man=no --generators=no` runs on their paths; a template is verified directly, and systemd instantiates it. The install is blocked by a non-zero exit status, or by any output line that names a staged unit or the staging directory. That covers errors and warnings alike, such as an unknown key or a command that is not executable. Output about other units is ignored: `verify` loads dependencies, and on a real host an unrelated unit's warning can appear in every run. A profile has no units, so nothing is verified for it.

### Profiles

10. **The profile file** (made while building). It is the checked request without its `type`, as JSON with a final newline, mode 0640, group `kbi-kernel`. If the `kbi-kernel` group does not exist, the request is refused rather than written with another group.

### Request handling

11. **One path for new and stored requests** (made while building). Rendering first checks the request completely: its grammar, the ring floor, the current approval record and the host. The units are then verified, and the files are written with their record. `rerender` takes the same path, so each stored request is checked again against the current floors and approval (ADR-0008 d15). An accepted request is answered with its record name, the files written, unchanged and removed, and any notes on saved files.

### What is built when

12. **Shim transports** (root). `stdio` and `http-remote` units are rendered with `ExecStart=/usr/lib/kbi/kbi-shim --config %d/shim.toml` and `LoadCredential=shim.toml:…`. `shim.toml` itself, and the request fields the HTTP transports need (remote endpoint, local port and path), come in Phase 8. Until then such units cannot start, and `verify` refuses them on a host without `kbi-shim`, which is correct. `http-local` requests are refused until Phase 8, because the loopback child needs network rules not yet decided. Shim units do not use the request's `entry`, which is to be revisited with the Phase 8 fields.
13. **Enabling, starting and restarting server units** (root) are not part of Phase 4. kbi-apply writes the units and reloads systemd. Enabling the socket at install and restarting on update (ADR-0010 d11, d14) are planned with the install flow in Phase 7.
14. **Per-agent template rendering is in Phase 4** (root), as the approved Phase 4 plan has it, not Phase 9. Phase 9 keeps:
    - enabling and disabling instances from agent records;
    - the per-instance home drop-ins;
    - root-agent instances;
    - kernel routing by agent and server.
15. **The Revision 2 template files** in `units/templates/` stay until Phase 7 (made while building). The tests of policy's Revision 2 `unit_gen.rs` read them, and both are removed together when policy's unit generation goes (ADR-0008 d6).

## Consequences

- A rendered unit's every directive comes from a template, and every value from an encoder. The golden units in `apply/tests/golden/`, which CI also lints and verifies, are the reference. architecture.md 3.7 to 3.9 and 3.11 are generated from them.
- Root sees one rule for config: every server has a config file. The CLI's install step writes it.
- A package whose entry needs a quote or backslash in its name must be repackaged.
- Host warnings about unrelated units do not block installs; warnings about KBI's own rendered units do.
- Units for shim transports exist before the shim does; they start once Phase 8 ships `kbi-shim` and `shim.toml`.

## Alternatives considered

- **A `config` field in the unit request.** Not chosen (root). It extends the request, and root preferred one uniform rule.
- **Treat any `verify` output as a failure, as CI does.** Rejected. On a real host, an unrelated unit's warning would block every install. CI keeps the strict rule, because it runs against a staged root that contains only KBI's units.
- **Escape quotes and backslashes in executable paths.** Not possible: systemd refuses them after unquoting.
- **`kbi-mcp-<server>-%i` as a per-agent runtime directory.** Rejected for the collision described in decision 6.
- **Delete `units/templates/` now.** Rejected: it would mean reworking policy's tests, which belongs to Phase 7.

## Verification needed

- `systemd-analyze verify` inside kbi-apply's own sandbox (`PrivateNetwork=yes`, `ProtectSystem=strict`, private `/tmp`), against the live unit directory (ADR-0008). Phase 4 live run.
