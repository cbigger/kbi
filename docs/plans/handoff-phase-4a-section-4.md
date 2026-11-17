# Handoff: Phase 4a section 4 (rendering)

Date: 2026-11-17
For: the next session, which picks up mid-phase with no conversation history.
**Status: section 4 is done.** Its decisions are in `docs/plans/phase-4-plan.md`, section 4 log. This handoff is kept as it was written; where it differs from that log, the log is right.

Read with: `docs/plans/README.md` (the working standard), `docs/plans/phase-4-plan.md` (the plan and its decisions log), and `docs/plans/briefing-remaining-phases.md` (everything after this section).

## Where things stand

- **Phases 0 to 3 are complete**, verified live on Debian 13 (`scripts/live/README.md`).
- **Phase 4 is split into 4a and 4b** (the Phase 4 plan, design decision 3). In Phase 4a:
  - section 1, the kbi-apply crate and its protocol, is committed as `c51937d`;
  - section 2, writing outputs, is committed as `da46323`;
  - section 3, typed requests, ring floors and approval checks, is committed as `df7caa0`;
  - **section 4, rendering, is in progress: nothing of it is committed.**
  - section 5, packages, is next after it.
- **Root's standing instruction:** no disposable-VM live run until the end of Phase 4. Keep going section by section, with CI green at each commit.
- **ADRs run to ADR-0027.** ADR-0027 narrows the YAML rule to package content only, and adds the generated catalog at `/etc/kbi/generated/catalog.json`.

## How the work is run

These come from `docs/plans/README.md` and must be followed:

1. **One section at a time.** Build it, test it, and commit with `scripts/ci.sh` green. Then report to root, and wait for approval before the next section.
2. **Every report lists the decisions made that the plan did not specify.** The same list goes into the plan's "Decisions made during implementation" section, under the section's heading.
3. **Larger or blocking issues pause the work** and go back to root.
4. **Reports are factual.** That includes mistakes in tests. Check counts before reporting them.
5. **A decision that changes an ADR's decision needs a new ADR**, plus the `Amended by:` header line, the register update and the architecture.md update. `scripts/check-adr-headers.py` enforces the header part in CI. Details that only fill a gap go into the plan's decisions log, and into register section 26 at the end of the phase.
6. **Commit trailer:** `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
7. **Build and test environment:**

   ```sh
   CARGO_TARGET_DIR=/home/user/.cache/kbi-audit-target TMPDIR=/home/user/.cache/kbi-audit-tmp scripts/ci.sh
   ```

   CI runs, in order:
   - fmt, build, clippy (all with warnings as errors) and tests;
   - unit lint and `systemd-analyze verify`;
   - the ADR header check;
   - a compile of the live scripts.
8. **No development mode** (ADR-0026 d4). Paths are parameters for tests only. The installed binaries use the fixed layout.

## The kbi-apply crate as it is

`apply/`, with the library `kbi_apply` and the binary `kbi-apply`, and `crates/kbi-apply-protocol/`.

| Module | What it does |
|---|---|
| `kbi-apply-protocol` | Framing (4-byte big-endian length, at most 64 KiB of JSON), `RequestType` and the socket each is accepted on, the envelope check (control characters refused everywhere), `Reply`, and the client `call()`. |
| `apply/src/peer.rs` | `SO_PEERCRED` plus `SO_PEERGROUPS` (constant 59, defined locally). `PeerRules`: `admin` takes uid 0; `units` takes uid 0 or the `kbi-apply-units` group. |
| `apply/src/audit.rs` | The append-only JSON-lines audit log. `writable()` is checked before every request: nothing is carried out while the log cannot be written. |
| `apply/src/outputs.rs` | `Outputs`: atomic writes inside the output roots, records with SHA-256 hashes under `<state>/records/<kind>/<name>.json`, foreign and edited files saved as `.kbi-saved-<time>`, removal of recorded paths only, and `daemon-reload` when something changed. `FileSpec { path, contents, mode, group, dir_mode }`. The `Systemd` trait has a real implementation, `Systemctl`. |
| `apply/src/requests.rs` | Strict serde types: `UnitRequest` (for `unit` and `per-agent-unit`), `ProfileRequest`, `Network`, `Host`, `Paths` and `Limits`. Grammar helpers, bounds, reserved environment keys, `SYSCALL_GROUPS` (empty), `CAPABILITIES` (`CAP_NET_BIND_SERVICE`), and `range_within` for CIDR containment. |
| `apply/src/approval.rs` | Strict YAML `Approval` records (root-authored), loaded with `load(dir, server)`. |
| `apply/src/checks.rs` | `check_unit(req, kind, approval, packages_dir)` and `check_profile(req, approval)`. They check grammar, the ring floor, the approval and the host state, and return every reason. |
| `apply/src/server.rs` | `ApplyConfig`, `serve` and `serve_with(..., Box<dyn Systemd>, Box<dyn Render>)`. `Handler::handle` dispatches `rerender`, `unit`, `per-agent-unit` and `profile`; the others answer "not available in this build yet". The `Render` trait has `NoRenderers` as a placeholder. |
| `apply/tests/protocol.rs` | Socket tests in temporary directories, run as the test's own UID (`PeerRules::admin_uid = getuid()`). |
| `spec/apply-request-schema.json` | The request schema. A test in `requests.rs` parses its examples through the real types. |

**Uncommitted:** `apply/src/layout.rs`, written at the very end of the last session and **not yet in `lib.rs`**. It holds the `Layout` struct: units, generated, sampling, config, credentials, approvals and packages directories, plus the `kbi-kernel` GID. It has `installed()`, `under(root)` for tests, `output_roots()` and `package_dir(server, digest)`. Use it or rework it. The intent is to replace `ApplyConfig`'s separate `output_roots`, `approvals_dir` and `packages_dir` fields with one `layout: Layout`.

**One decision in `layout.rs` is not yet logged anywhere.** `package_dir` names a package directory by the digest's hex part alone, `/var/lib/kbi/packages/<server>/<hex>/`, without the `sha256:` prefix. A `:` in a path would be read as the source and destination separator in `BindReadOnlyPaths=` and `BindPaths=`. ADR-0010 d10 and architecture.md 10.4 write `packages/<name>/<digest>/` without saying which form. If you keep this:
- log it as a section 4 decision;
- change `checks.rs::host_state`, which currently joins the full `sha256:…` digest, to use `Layout::package_dir`;
- update the tests in `checks.rs` and `tests/protocol.rs`, which create `packages/postgres/sha256:aaa…`.

It is a clarification, not an ADR change, unless root decides otherwise.

## Section 4: what to build

From the Phase 4 plan, section 4, and ADR-0008 d6 to d9, d16 and d17:

1. **Compiled-in templates**, emitted from code. A template decides which directives exist; request fields only supply values. The reference output is in architecture.md:
   - **3.7:** Ring 1, socket transport, direct network. The `kbi-mcp-<server>.socket` and `.service` pair.
   - **3.8:** Ring 1, `http-remote` through `kbi-shim`, proxied network. Adds `Requires=` and `After=` on `kbi-egress@<server>.socket`, and binds the egress socket into the unit's `RuntimeDirectory=`.
   - **3.9:** Ring 2, stdio through `kbi-shim`. Adds `PrivateUsers=`, `TemporaryFileSystem=/var:ro`, a read-only bind of the package directory, `InaccessiblePaths=` and the stricter syscall deny list.
   - **3.11:** per-agent template units, `kbi-mcp-<server>@.socket` and `@.service`, run as `User=%i` with `ProtectHome=tmpfs`. The per-instance home drop-in depends on agent records, so it belongs to Phase 4b or 9; the template pair is section 4.

   Identity follows ADR-0020:
   - a shared server runs as `User=` and `Group=` `kbi-mcp-<server>`, with `StateDirectory=kbi/servers/<server>`, or `kbi/sandbox/<server>` at Ring 2, mode 0700;
   - **no `DynamicUser=` anywhere.**

   The ring floors are in architecture.md 3.4 and ADR-0020 d6. Every non-root identity gets `ProtectSystem=strict`, `PrivateTmp=yes`, `RemoveIPC=yes`, `NoNewPrivileges=yes`, `RestrictSUIDSGID=yes`, and `ProtectHome=yes` (shared) or `tmpfs` (per-agent).
2. **Per-directive encoders** (ADR-0008 d8):
   - command lines use systemd quoting, with `%` as `%%` and `$` as `$$`;
   - `Environment=` values are quoted;
   - paths are re-checked before emission;
   - integers and enums are formatted from their typed form.

   `ExecStart` is always the package's entry file, or `/usr/lib/kbi/kbi-shim --config %d/shim.toml` for `stdio`, `http-local` and `http-remote` transports, and never carries a prefix (ADR-0008 d9).
3. **Network rendering** (ADR-0012 d8, d14; ADR-0024):
   - `none` → `PrivateNetwork=yes` and `RestrictAddressFamilies=AF_UNIX`;
   - `direct` → `IPAddressAllow=` for the ranges, plus `127.0.0.53/32` with `resolver: system`, then `IPAddressDeny=any`;
   - `proxied` → `PrivateNetwork=yes` and the egress socket bind.

   Egress instance units and `egress.toml` are Phase 8. Leave a clear seam rather than rendering them now.
4. **Generated configuration.** `shim.toml` goes under `/etc/kbi/generated/servers/<server>/` (0600, directory 0700). Its exact content is a kbi-shim matter (Phase 8). Render only what section 4 needs, or defer it and record that.
5. **Profiles.** A `profile` request writes `/etc/kbi/sampling/<server>.json`, mode 0640, group `kbi-kernel`: the request without its `type`. Use `FileSpec.group = layout.kernel_gid`.
6. **Writing and verifying** (ADR-0008 d16). `systemd-analyze verify` runs on the rendered units before they are installed, and any error blocks the install. That needs the package entry and helpers to exist. Make verification a trait or step that tests can stub, like `Systemd`, and add a real implementation. `scripts/verify-units.sh` shows how the repository runs it against a staged root with stub executables.
7. **Wire it in:**
   - replace the "passes every check; rendering arrives in section 4" replies in `server.rs` with render, verify and `Outputs::apply`;
   - implement `Render` for real, so `rerender` re-renders stored `unit`, `per-agent-unit` and `profile` records;
   - **re-check the stored request against the current approval and floor during `rerender`** (ADR-0008 d15).
8. **Tests** (ADR-0008 d17):
   - golden files per ring and transport. The architecture.md 3.7 to 3.9 and 3.11 units are the natural goldens, adjusted where ADR-0020 or later decisions changed them;
   - a round-trip test that parses each rendered unit and asserts the exact set of directives;
   - hostile values for every field: newlines, `%`, `$`, backslashes, quotes, command prefixes such as `-`, `@`, `+` and `!` on `ExecStart`, and over-long strings. Most are already rejected by section 3; the encoders must be safe anyway.
9. **Clean-up:** delete the Revision 2 relics `units/templates/*.template` (`DynamicUser=yes`, "GENERATED BY kbi-policy"), now replaced by compiled-in templates. `scripts/verify-units.sh` already excludes `units/templates/`.

## Open questions to raise with root in the section 4 report

These were asked at the end of section 3 and not yet answered. The code keeps the conservative choice:
1. **Syscall groups.** `SYSCALL_GROUPS` is empty, so requests can add none. Keep it empty until a package needs one?
2. **Capabilities at Ring 0.** ADR-0008 d1 says "Ring 1 only", followed literally, so Ring 0 packages get no capabilities. Was that intended?

Also new in section 4: the package-directory naming above.

## After section 4

- **Section 5, packages** (ADR-0010 d7 to d11; ADR-0021 d1 to d3; architecture.md 10.4):
  - our own strict ustar and pax reader (design decision 4);
  - the archive passed as a file descriptor over `admin` with SCM_RIGHTS, and SHA-256 computed while reading;
  - quarantine at `/var/lib/kbi/quarantine/<digest>/` (0755);
  - install by atomic rename, only for the approved digest;
  - 24-hour expiry;
  - hostile archive fixtures.
- **Then Phase 4b**, sections 6 to 10: see the briefing.
