# Phase 4 Plan: kbi-apply

Date: 2026-11-10
Status: Draft for review
References: architecture.md sections 3.4, 3.10, 9, 10 and 15 (Phase 4); ADR-0008, ADR-0009, ADR-0010, ADR-0011, ADR-0020, ADR-0021, ADR-0022, ADR-0024, ADR-0025 d4

## Goal

kbi-apply, the only writer of derived host state, exists and works, together with what root needs to use it. That covers:
- typed requests checked against the ring floor and the approval record, and units rendered from compiled-in templates;
- outputs written atomically, with recorded hashes;
- packages unpacked by a strict tar reader into quarantine and installed by digest;
- agent and server accounts through the configured back end;
- the kernel told about every change that affects it;
- `kbi platform install` and the `kbi agent` commands.

The install flow (`kbi install`), which needs policy and the registry, stays in Phase 7. Phase 4 builds and tests everything it calls.

## Size, and a proposed split

This is the largest phase in the plan: about ten sections, against four to seven for each earlier phase. The parts divide naturally:

- **Phase 4a, kbi-apply's core.** Protocol, outputs, rendering and packages. Root-only machinery, testable almost entirely in the test suite.
- **Phase 4b, accounts and integration.** Accounts and agent records, the kernel's control socket and catalog, `kbi agent`, and `kbi platform install`. This is what makes kbi-apply visible to agents and root, and what the live checks exercise.

Each half gets its own decisions log and live checks. The numbering stays Phase 4 (ADR-0025 d1).

## Sections

### Phase 4a: kbi-apply's core

1. **The apply crate and its protocol.**
   - `kbi-apply` takes its sockets from systemd: `units` from policy, and `admin` from the root CLI.
   - Peer rules: `admin` requires SO_PEERCRED uid 0; `units` requires membership of `kbi-apply-units`. The socket a request arrives on decides which request types are allowed (ADR-0008 d11).
   - Messages are length-prefixed JSON, at most 64 KiB, parsed strictly: unknown fields are rejected, and control characters are refused in every string. Replies are synchronous: accepted, or rejected with reasons.
   - Every request is appended to `/var/lib/kbi/audit/apply.log`.
   - A client module in the CLI.
2. **Writing outputs** (ADR-0008 d12 to d15, d18):
   - atomic writes: a temporary file with `O_NOFOLLOW` and exclusive creation, `fsync`, then rename;
   - the accepted request and a hash of each written file are stored in `/var/lib/kbi/apply/`;
   - a root-edited generated file is saved as `<file>.kbi-saved-<timestamp>` and regenerated;
   - only recorded paths are ever deleted, and drop-ins kbi-apply did not write are never touched;
   - `daemon-reload` after writing, and the `rerender` verb.
3. **Typed requests and checks** (ADR-0008 d1 to d5; ADR-0020):
   - `spec/apply-request-schema.json`, with request types for a shared server unit, a per-agent template pair, a socket unit and a profile;
   - the compiled-in ring floors;
   - checks against the approval record. A request that exceeds it is rejected in full, never clamped.
4. **Rendering** (ADR-0008 d6 to d9, d16, d17):
   - compiled-in templates per ring and transport, and per-directive encoders: systemd quoting with `%%` and `$$`, quoted `Environment=`, paths re-checked before emission;
   - `systemd-analyze verify` before installing;
   - golden-file tests, a round-trip test of the directives, and hostile values for every field.
5. **Packages** (ADR-0010 d7 to d11; ADR-0021 d1 to d3):
   - the archive is passed as a file descriptor over `admin` (SCM_RIGHTS), with SHA-256 computed while reading;
   - the strict tar reader;
   - quarantine at `/var/lib/kbi/quarantine/<digest>/` (0755);
   - install by atomic rename to `/var/lib/kbi/packages/<server>/<digest>/`, only for the approved digest;
   - expiry of quarantine entries after 24 hours;
   - hostile archive fixtures.

### Phase 4b: accounts and integration

6. **Agent records and accounts** (ADR-0009 d2 to d8, d13 to d16; ADR-0011; ADR-0022 d4 to d7):
   - the agent record schema;
   - applying a record: create or adopt the account, `kbi-agents`, `kbi-server-<name>` memberships, `kbi-exec`, extra groups;
   - removing an agent;
   - the shadow-utils back end (default) and the userdb back end;
   - `kbi-apply-boot.service` (`--apply-records`);
   - server accounts `kbi-mcp-<name>` and `kbi-server-<name>` groups, as functions that the Phase 7 install flow calls (ADR-0020 d2, d9 to d11).
7. **The kernel's control socket and catalog** (ADR-0009 d12; ADR-0025 d4):
   - the kernel accepts one-way notifications on `kernel-control.sock`, from uid 0 peers only;
   - agent changed or removed: an immediate `RefreshPermissions` for that account (Phase 3's path);
   - server added, changed or removed: the catalog reloads;
   - kbi-apply notifies after each change that affects the kernel;
   - installed packages join the kernel's catalog (design decision 2).
8. **`kbi agent`** (ADR-0009 d3, d5): `add`, `grant`, `revoke`, `grant-exec`, `revoke-exec`, `allow-path`, `deny-path`, `remove` and `refresh`.
   - The CLI writes the record, and kbi-apply applies it.
   - `refresh` notifies the kernel directly.
   - A record listing a kernel-bypassing group (`kbi-system`, `kbi-apply-units`) gets a warning, not a refusal.
   - Path grants are stored in the record; their rendering into core-fs drop-ins is Phase 5.
9. **`kbi platform install`** (ADR-0025 d4):
   - applies `sysusers.d` and `tmpfiles.d`;
   - chooses the account back end and `home_base`, and writes `apply.toml`;
   - for userdb, narrows kbi-apply's writable paths with a drop-in;
   - enables `kbi.target`;
   - requirement checks, refusing with the fix named: systemd 250 or later, systemd-resolved and its stub (ADR-0024), one filesystem for quarantine and packages (ADR-0010), and userdb only where nss-systemd and systemd-userdbd are active (ADR-0022 d5).
10. **Live-host checks** (`scripts/live/phase4.py`):
    - platform install on a stock Debian 13, which needs systemd-resolved, so its checks finally run (ADR-0024);
    - `kbi agent add`, `grant` and `revoke`, reaching a connected agent at once through the control socket rather than after the refresh interval;
    - `kbi agent remove`;
    - staging a hostile archive refused, and a good one accepted.

## Design decisions

These two need root's decision:

1. **Approval records and "kbi-apply parses no YAML".**
   - **The conflict.** ADR-0010 d7 says kbi-apply parses no YAML. Approval records are YAML (architecture.md 10.1), and kbi-apply must read them to check every request. The rule's purpose is to keep package-supplied YAML, which is untrusted, away from root's process. Approval records are written by root, but the YAML parser would still run in kbi-apply.
   - **Recommendation:** approval records become TOML, like agent records. kbi-apply then parses no YAML at all, and both root-authored record types share a format. This needs an ADR, and changes architecture.md 10.1.
   - **Alternative:** keep YAML and narrow the rule to "parses no package-supplied YAML".
2. **How the kernel learns installed servers.**
   - **The gap.** The catalog needs, per installed server:
     - its summary and skill URI, from the manifest, which is world-readable;
     - its ring, session cap and instancing, from the approval record, which is 0600 root and unreadable to the kernel.

     The catalog must also survive kernel restarts, so a one-off notification is not enough.
   - **Recommendation:** kbi-apply writes a generated catalog, `/etc/kbi/generated/catalog.json` (0640 root:kbi-kernel), derived from approvals and manifests, on every install, update and uninstall. The kernel reads it at startup and again on a server notification. It is a new derived output, owned by kbi-apply, so it needs an ADR and a new ownership-table row.
   - **Alternative:** the kernel parses installed manifests itself and gets approval fields through notifications. That puts untrusted YAML into the kernel and loses approval fields across restarts.

These are my calls unless you say otherwise:

3. **Split Phase 4 into 4a and 4b** as above, each with its own decisions log and live checks.
4. **The tar reader is our own**: a small ustar and pax reader that accepts only what ADR-0010 d9 allows. It is root-run parsing of untrusted input, so its whole surface stays small, auditable and fuzzable. The `tar` crate is general-purpose and would need its permissiveness filtered afterwards.
5. **Fuzzing now means hostile fixtures in the test suite**: hostile request fields, hostile archives and malformed messages, run in CI. Coverage-guided fuzz targets, which need a nightly toolchain, are Phase 14.
6. **Control-socket messages** are newline-delimited JSON, one-way and small: `agent-changed {user}`, `agent-removed {user}`, `server-changed {server}`. The kernel maps a user to a UID through NSS, off the router. `kbi agent refresh` sends `agent-changed` directly, since root can open the socket.
7. **Shadow-utils is driven by its own tools**: `useradd`, `usermod`, `gpasswd`, `groupadd`, `userdel`. They are run by kbi-apply with fixed argument lists and validated names, never through a shell. Their own locking applies.
8. **Testing without root.** Protocol, outputs, rendering and the tar reader are tested in the test suite against temporary directories, as with the kernel's driver. Their paths are parameters, not a running mode (ADR-0026 d4). Account back ends and platform install are checked live.
