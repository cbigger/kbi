# Phase 4 Plan: kbi-apply

Date: 2026-11-10
Status: Approved 2026-11-11; Phase 4a complete (sections 1 to 5); Phase 4b next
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

Each half gets its own decisions log. The numbering stays Phase 4 (ADR-0025 d1). Phase 4a's root-only checks run with 4b's in section 10 (ADR-0043 d15).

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
   - quarantine at `/var/lib/kbi/quarantine/<hex>/` (0755; ADR-0043 d10);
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

Decided 2026-11-11. Decisions 1 and 2 are recorded in ADR-0027; decisions 3 to 8 were accepted as proposed, and are recorded in ADR-0040.

These two needed root's decision:

1. **Approval records and "kbi-apply parses no YAML".**
   - **The conflict.** ADR-0010 d7 says kbi-apply parses no YAML. Approval records are YAML (architecture.md 10.1), and kbi-apply must read them to check every request. The rule's purpose is to keep package-supplied YAML, which is untrusted, away from root's process. Approval records are written by root, but the YAML parser would still run in kbi-apply.
   - **Decided:** the rule is narrowed to "kbi-apply parses no package-supplied YAML". Approval records stay YAML: TOML or YAML for a root-authored record makes no difference to the threat (ADR-0027 d1).
2. **How the kernel learns installed servers.**
   - **The gap.** The catalog needs, per installed server:
     - its summary and skill URI, from the manifest, which is world-readable;
     - its ring, session cap and instancing, from the approval record, which is 0600 root and unreadable to the kernel.

     The catalog must also survive kernel restarts, so a one-off notification is not enough.
   - **Decided:** kbi-apply writes `/etc/kbi/generated/catalog.json` (0640 root:kbi-kernel) from approval records alone. Under decision 1 kbi-apply cannot read manifests, so the approval record gains `summary` and `skill_uri`, filled by the CLI from the registry's validation and approved by root in the review. How it is secured (ADR-0027 d3 to d6):
     - one writer, root-run kbi-apply, with the atomic writer and a recorded hash;
     - readable by the kernel only;
     - every entry checked by kbi-apply before writing and by the kernel when reading, with a 1 MiB cap and strict JSON;
     - an invalid file keeps the previous catalog;
     - control-socket notifications only trigger a re-read and carry no data, and only uid 0 can send them.

These are my calls unless you say otherwise:

3. **Split Phase 4 into 4a and 4b** as above, each with its own decisions log and live checks. (Amended by ADR-0043 d15: 4a's root-only checks run with 4b's in section 10.)
4. **The tar reader is our own**: a small ustar and pax reader that accepts only what ADR-0010 d9 allows. It is root-run parsing of untrusted input, so its whole surface stays small, auditable and fuzzable. The `tar` crate is general-purpose and would need its permissiveness filtered afterwards.
5. **Fuzzing now means hostile fixtures in the test suite**: hostile request fields, hostile archives and malformed messages, run in CI. Coverage-guided fuzz targets, which need a nightly toolchain, are Phase 14.
6. **Control-socket messages** are newline-delimited JSON, one-way and small: `agent-changed {user}`, `agent-removed {user}`, `server-changed {server}`. The kernel maps a user to a UID through NSS, off the router. `kbi agent refresh` sends `agent-changed` directly, since root can open the socket.
7. **Shadow-utils is driven by its own tools**: `useradd`, `usermod`, `gpasswd`, `groupadd`, `userdel`. They are run by kbi-apply with fixed argument lists and validated names, never through a shell. Their own locking applies.
8. **Testing without root.** kbi-apply runs as root and writes root-owned places. The test suite, CI and development sessions run as an ordinary user. So kbi-apply's functions take their target directories, and the UID treated as root on the admin socket, as parameters. The test suite points them at temporary directories and exercises the real code: protocol, request checks, rendering, atomic writes with hashes, and the tar reader against hostile archives. This is the same pattern as the kernel driver's `run_dir`, and not a running mode: the installed binary always uses the fixed paths and runs as root (ADR-0026 d4). What cannot be done unprivileged is checked live in the VM:
   - creating accounts with `useradd` and `gpasswd`;
   - root ownership of files (the tests check modes);
   - `daemon-reload` against the real systemd;
   - the sockets' peer rules end to end. The rule itself is tested as a function of UID and groups.

## Decisions made during implementation

Recorded as each section is done (docs/plans/README.md).

### 4a section 1: the apply crate and its protocol

These decisions are recorded in **ADR-0030**, at root's instruction that every decision gets an ADR. The list below is the working record; where it and ADR-0030 differ, the ADR is right.

1. **A shared protocol crate.** `crates/kbi-apply-protocol` holds framing, request types, envelope checks, replies and the client (`call`), for kbi-apply and the CLI. The CLI uses it from Phase 4b, when it gains its first apply commands.
2. **Framing.** A 4-byte big-endian length, then JSON, at most 64 KiB. An empty or oversized message is answered with a rejection, and then the connection is closed, because the stream cannot be resynchronised. A truncated message closes the connection.
3. **The envelope.**
   - A request is a flat JSON object with a string `type`.
   - Every string and every key is refused if it contains any Unicode control character (C0, DEL and C1), before the type is looked at.
   - Each type's own fields are parsed strictly by that type's handler, from section 3 on.
4. **Request types and sockets.** `units` takes `unit`, `per-agent-unit` and `profile`. `admin` takes `stage-package`, `install-package`, `apply-agent`, `remove-agent`, `uninstall-server` and `rerender`. A type sent to the wrong socket is rejected and audited.
5. **Peer rules.**
   - `admin` admits uid 0 only. `units` admits uid 0, or a member of `kbi-apply-units` by primary or supplementary group.
   - Groups are read with `SO_PEERGROUPS`, the connected process's actual groups. Policy gets the group from `SupplementaryGroups=` in its unit, which an NSS lookup would not show. The constant (59, Linux's generic ABI) is defined locally.
   - If `kbi-apply-units` does not exist, `units` admits only root.
   - A refused peer gets one rejection naming its UID, recorded with no request.
6. **One request at a time,** across all connections, so host changes never interleave. Several requests may share a connection and are answered in order.
7. **Timeouts.** A connection that sends nothing for 30 seconds is closed. kbi-apply exits after 60 seconds with no connections, and systemd starts it again on the next one.
8. **The audit log.**
   - One JSON line per request: time (RFC 3339, UTC), socket, peer UID and PID, the request, accepted, reasons.
   - An unparseable message is quoted, lossily and up to 1 KiB, as `unparsed`.
   - The file is 0600 in a 0700 directory, opened append-only and with `O_NOFOLLOW`.
   - If the log cannot be written, the record is logged to the journal at error level. From section 2 on, no request is carried out while that is so (root's decision, 2026-11-11).
9. **Placeholders.** Until later sections add them, every request type is rejected with "<type> requests are not available in this build yet". `--apply-records`, for `kbi-apply-boot.service`, is refused as an unsupported argument until Phase 4b.
10. **Paths are parameters.** `ApplyConfig::installed()` holds the fixed paths, root as UID 0, and `kbi-apply-units` from NSS. The tests pass temporary paths and the test's own UID and GID (design decision 8).

### 4a section 2: writing outputs

These decisions are recorded in **ADR-0031**, at root's instruction that every decision gets an ADR. The list below is the working record; where it and ADR-0031 differ, the ADR is right.

1. **No unrecorded changes** (root's decision). Before a request is handled, the audit log is opened for appending. If that fails, the request is refused ("no request is carried out until it can"), and its record goes to the journal.
2. **Records.**
   - One file per request subject: `<state>/records/<kind>/<name>.json`, holding the accepted request and the `sha256` of each file written for it.
   - The kind is the request type. The name must follow the server-name or username grammar, so a record path cannot leave the records directory.
   - Records are 0600 in 0700 directories.
3. **Output roots.** Generated files are written only under `/etc/systemd/system`, `/etc/kbi/generated` and `/etc/kbi/sampling`. Every target must be absolute, normalized and strictly inside a root, and all of a request's targets are checked before any is written. A recorded path is checked again before removal, so a corrupt record cannot reach outside. Packages and quarantine are handled separately, in section 5.
4. **Foreign files.** A file kbi-apply did not record, found where it must write, is saved aside like a root edit before being replaced. A symlink at a target is replaced, not followed, and the symlink itself is what is saved.
5. **Saved names.** `<file>.kbi-saved-<YYYYMMDDTHHMMSSZ>`, numbered if that name is taken.
6. **Removal.**
   - A file dropped from a request's output set, or recorded for a removed subject, is deleted if it still matches its hash.
   - One root edited is saved aside instead of deleted, so an edit is never lost.
   - A missing file is skipped. Empty directories are left in place.
7. **Unchanged files** are not rewritten. A file is unchanged when it matches both its record and the new contents. `daemon-reload` runs once per request, and only if a file was written or removed.
8. **The atomic write.**
   - A temporary `.<name>.kbi-tmp-<pid>` in the destination directory, created exclusively with `O_NOFOLLOW`.
   - The mode is set explicitly, whatever the umask. An optional group is set with `fchown`; the owner stays root.
   - The file and the directory are synced. The temporary file is removed on failure.
   - Missing parent directories are created with the file's directory mode: 0755 by default, 0700 for records.
9. **Known limitation: partial failure.** A request's files are written one by one, and its record is stored after all of them. If a write fails part-way, the files already written are not in the record. The next apply treats them as foreign and saves them aside: nothing is lost, but they show up as saved files. Storing the record as each file is written would avoid this, and can be done if it proves to matter.
10. **`rerender`** re-applies every stored request through the renderers, in record order. The reply is accepted and lists, in its result, the records re-rendered (with whether each changed), those that failed with their reasons, and notes on saved files. A record that fails keeps its files. The renderers sit behind an interface; until sections 3 and 4 there are none, so every stored record would be reported as failed.
11. **`serve_with`** takes the systemd and the renderers, so the tests record `daemon-reload` instead of running it and use a test renderer. `serve` uses the real ones.

### 4a section 3: typed requests and checks

These decisions are recorded in **ADR-0032**, at root's instruction that every decision gets an ADR. The list below is the working record; where it and ADR-0032 differ, the ADR is right.

1. **Shapes.** `unit` and `per-agent-unit` share one shape. `home_access` is required for `per-agent-unit` and refused for `unit`. `profile` is the profile document of architecture.md section 5, plus `type`. `spec/apply-request-schema.json` describes all three. A test parses each of its examples through the strict Rust types and checks that every property the schema names is shown, so the schema cannot drift from the code unnoticed.
2. **Bounds.**
   - lists at most 64, strings at most 4,096 bytes, credentials at most 32, entry paths at most 255;
   - memory 16 MiB to 1 TiB in bytes, tasks 1 to 65,536, CPU 1 to 10,000 percent, sessions 1 to 64;
   - versions `[A-Za-z0-9._+~-]{1,64}`, digests `sha256:` and 64 lowercase hex digits.
3. **Reserved environment keys:** `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `NOTIFY_SOCKET`, `CREDENTIALS_DIRECTORY`, `INVOCATION_ID`, `JOURNAL_STREAM`, `MAINPID`, the systemd `*_DIRECTORY` variables, and every key starting `LD_`, `LISTEN_`, `SYSTEMD_`, `WATCHDOG_` or `KBI_`.
4. **Closed sets.**
   - **Open question:** the additional syscall groups a request may name are an empty set for now. ADR-0008 asks for a closed set, and no package has needed one yet, so each group added later is a decision for root.
   - Capabilities: `CAP_NET_BIND_SERVICE` only.
5. **Ring floors.**
   - Ring 2: no network, `socket` or `stdio` only, no syscall groups, home access read-only at most.
   - **Open question:** capabilities are Ring 1 only, as ADR-0008 d1 says, so a Ring 0 package gets none either.
   - The floors hold whatever the approval says.
6. **Against the approval.**
   - Ring, transport and package must equal the approval's, not merely stay within them. Ring 0 needs an approval that grants it.
   - Instancing must match the request type.
   - Direct ranges must lie within an approved destination, by CIDR. Ports must be approved. `resolver: system` needs it approved.
   - Proxied hosts are matched by `host:port` against `hosts` and `auth_hosts`. A private destination must carry a range within its approved range.
   - A path must equal an approved path or lie inside it; a sibling sharing a prefix is not inside. Read-only paths may fall under approved read-write ones.
   - Capabilities, limits, the session cap and home access must stay within the approval. Memory (`1G`) and CPU (`50%`) are parsed from the approval, and an invalid approval value is reported.
7. **Host state**, checked only when everything else passes:
   - no symlink along a request path. Only existing prefixes are checked; a path need not exist;
   - the entry must be a regular file at `<packages>/<server>/<digest>/<entry>`, with no symlink inside the package along the way.
8. **Profiles.**
   - The ring must equal the approval's. Sampling and elicitation are enabled only where approved.
   - Per-tool `max_tokens` and `max_rounds` stay within the approval, and the profile's limits within the largest approved per-tool values.
   - `max_concurrent` is 1 to 16.
   - `tool_use_policy` must be `scope: own_only` and `cross_service: never`, fixed by ADR-0018 d11.
   - `max_message_chars` is 1 to 1,000,000; a tool's purpose is at most 512 characters.
   - Elicitation tools must be approved.
9. **Approval records** are parsed strictly: an unknown field is named in the rejection, so a typo in root's record cannot silently change its meaning.
   - a symlinked record is refused, and records are capped at 256 KiB;
   - the record's `server` must match its file name;
   - the server name is validated before the record's path is formed.
10. **Bug found by the tests and fixed:** `Path::components` silently drops a `.` in the middle of a path, so `/srv/./x` passed the path grammar. Paths and entries are now checked as text, segment by segment.
11. **Until section 4,** a `unit` or `profile` request that passes every check is answered "the request passes every check; rendering … arrives in Phase 4a section 4". Its outcome is a rejection, and it is audited.
12. **Still to do:**
    - `spec/sampling-profile-schema.json` is empty. The profile's shape is described in `apply-request-schema.json` for now.
    - The `units/templates/*.template` files are Revision 2 relics (`DynamicUser=yes`, written by policy). Section 4 replaces them with compiled-in templates (ADR-0008 d6).

### 4a section 4: rendering

These decisions are recorded in **ADR-0029** (and ADR-0028 for path grants and Ring 0 capabilities), at root's instruction that every decision gets an ADR. The list below is the working record; where it and ADR-0029 differ, the ADR is right.

**Root's decisions in the scope check** (2026-11-17):

1. **Every server receives its config file.** Every unit loads `config` from `/etc/kbi/config/<server>/config` and sets `KBI_CONFIG=%d/config`. The CLI writes the file at every install (Phase 7), empty when the package declares no config keys; until then, root creates it, for example with `touch`. A missing file stops the unit (`status=243/CREDENTIALS`, tested on systemd 257), and an empty one works. No request field was added. Recorded in ADR-0029 d1.
2. **Shim transports.**
   - `stdio` and `http-remote` units are rendered: `ExecStart=/usr/lib/kbi/kbi-shim --config %d/shim.toml` and `LoadCredential=shim.toml:…`. `shim.toml` itself is not written; it, and the HTTP fields the request lacks (remote endpoint, local port and path), come with Phase 8. Until then such units cannot start, and on a real host `verify` refuses them while `kbi-shim` is absent, which is correct.
   - `http-local` is refused: "http-local units arrive with kbi-shim's local HTTP support in Phase 8". Its loopback child needs address families and network rules no decision defines yet.
   - Shim units do not use the request's `entry`, yet section 3's checks still require it to be a file in the package, which a remote package may not have. To revisit with the Phase 8 transport fields.
3. **Ring 0:** the identity floor and the network block, with no `SystemCallFilter=`. `SystemCallErrorNumber=EPERM` stays, as every server template sets it (ADR-0012 d4).
4. **`@privileged` is denied at Rings 1 and 2,** for shared and per-agent servers alike. bind() is not in it, so `CAP_NET_BIND_SERVICE` is unaffected. architecture.md 3.7 and 3.8 are corrected.
5. **Path grants** are binds, and a hidden directory holding a grant becomes an empty read-only tmpfs: ADR-0028 d1 and d2.
6. **Direct-mode ports are not enforced by units:** systemd has no outbound port filter. Recorded in `docs/notes/firewall-and-direct-mode-ports.md`, not an ADR, with the nftables direction root prefers for a later firewall component. The rendered unit's network comment says so.
7. **Enabling, starting and restarting units are not done in section 4.** kbi-apply writes the files and reloads systemd. ADR-0010 d14 has kbi-apply enable the socket at install, and an update restarts the server; no Phase 4 section covers either, so they are to be planned with the install flow (Phase 7).
8. **Per-agent template pairs are rendered in section 4,** as this plan's sections 3 and 4 say. architecture.md section 15 still lists them under Phase 9, and is updated at the end of the phase. Per-agent state is `StateDirectoryMode=0700`.
9. **Package directories are named by the digest's hex part alone,** `/var/lib/kbi/packages/<server>/<hex>/` (`Layout::package_dir`): a `:` would be read as the separator in `BindReadOnlyPaths=` and `BindPaths=`. A clarification of ADR-0010 d10 and architecture.md 10.4, which did not say which form. The section 3 check (`host_state`) uses the same function. Recorded in ADR-0029 d2.
10. **Section 3's open questions:** the syscall-group set stays empty; capabilities are refused at Ring 2 only, so Ring 0 may have them (ADR-0028 d3). `checks.rs` changed accordingly.

**Changed from what root agreed:**

11. **A proxied per-agent instance's runtime directory is `kbi-mcp-<server>@%i`,** not `kbi-mcp-<server>-%i` as proposed. With `-`, server `notes` for agent `alice` and a shared server named `notes-alice` would share `/run/kbi-mcp-notes-alice`. `@` is in no server name, and systemd accepts it (verified with `systemd-analyze verify`).
12. **`units/templates/*.template` are not deleted.** The tests of policy's Revision 2 `unit_gen.rs` read them with `include_str!`, which the scope check missed and CI caught. They go with `unit_gen.rs` in Phase 7 (ADR-0008 d6; architecture.md section 16). This corrects section 3's item 12.

**Made while building:**

13. **Modules.** `render/encode.rs` (encoders), `render/unit.rs` (templates), `render/profile.rs`, `verify.rs`, and `layout.rs`, now in use. The `Render` trait moved to `render`. `ApplyConfig` has one `layout` in place of `output_roots`, `approvals_dir` and `packages_dir`.
14. **One path for new and stored requests.** `Renderer` parses the request, loads the approval, checks everything including the host state, and renders. The handler then verifies the units and applies the files. `rerender` takes the same path, so every stored request is checked again against the current floors and approval (ADR-0008 d15). An accepted request is answered with its record and the files written, unchanged and removed, and any saved-file notes.
15. **Encoders.**
    - Directive names are compile-time constants. Values reach a unit only as `Encoded`, which only the encoders make.
    - Template text is checked again: plain characters only, and `%` only as `%i` or `%d`.
    - Command-line words, `Environment=` assignments and bind paths are always double-quoted, with `\` and `"` escaped and `%` as `%%`; `$` as `$$` on command lines only (`Environment=` does not expand it); `:` as `\:` in bind paths.
    - A control character is refused, never written. Paths are re-checked against the path grammar.
    - Address ranges are re-parsed and written in canonical form. Sizes take a `K`, `M`, `G` or `T` suffix when exact.
16. **Executable paths.** systemd 257 refuses a quote or backslash in an executable path ("Executable path contains special characters", a fatal unit error), found by the systemd round-trip test. The encoder refuses them, and the `entry` grammar from section 3 now excludes `\`, `"` and `'`, so such a request is rejected with a plain reason. The schema says so.
17. **Template details.**
    - `MemoryHigh=` is three quarters of the memory limit, as in every example.
    - `RestartSec=3` at Rings 0 and 1, and 5 at Ring 2. `StartLimitIntervalSec=60` and `StartLimitBurst=3`, in `[Unit]`, and `LimitNOFILE=256` at Ring 2 only, as in 3.9.
    - `PrivateDevices=yes` and `PrivateMounts=yes` at every ring. 3.11 omitted them, and `MemoryHigh=` and `CPUQuota=`, as an abridged example.
    - `@network-io` is not listed in allow lists, because `@system-service` includes it (checked with `systemd-analyze syscall-filter`).
    - `RestrictAddressFamilies=` is always `AF_UNIX`, or `AF_UNIX AF_INET AF_INET6`.
    - Descriptions are `KBI MCP Server: <server>` (with `, agent %i` per agent), without 3.8's and 3.9's suffixes. The ring, transport and network are in the header comment and `KBI_RING`.
    - `IPAddressAllow=` is never written empty, since an empty assignment resets the list.
    - At Ring 2, a grant beneath `/root` is covered by `ProtectHome=tmpfs`, which already makes `/root` an empty read-only tmpfs. `/root` only leaves the `InaccessiblePaths=` list; no second tmpfs is mounted there.
    - Units are 0644. A per-agent socket has `DirectoryMode=0755`, like core-fs.
18. **Profiles.** The request without its `type`, as pretty JSON with a final newline, at mode 0640, group `kbi-kernel` (`Layout::kernel_gid`). A profile is refused if the group does not exist.
19. **Verification.**
    - The units are staged in a new directory under kbi-apply's private `/tmp`. `systemd-analyze verify --man=no --generators=no` runs on their paths; a template is verified directly, and systemd instantiates it.
    - The install is blocked by a non-zero exit, or by any output line that names a staged unit or the staging directory.
    - Output about other units is ignored: `verify` loads dependencies, and on a real host an unrelated unit's warning can appear in every run (seen on the development host).
    - A profile has no units, so nothing is verified for it.
20. **Tests.**
    - Golden files for 8 cases, 16 units in `apply/tests/golden/`: the 3.7, 3.8, 3.9 and 3.11 examples; Ring 0; Ring 1 with every field, a home grant and the resolver; Ring 2 with grants under `/srv` and `/var`; and a proxied per-agent unit. `KBI_BLESS=1` rewrites them.
    - CI's unit lint and `systemd-analyze verify` cover the goldens too. To stub the executables, `scripts/verify-units.sh` now reads a quoted `ExecStart=` path.
    - A round trip asserts the exact directives and values of the postgres unit and socket, and decodes every request value back.
    - 21 hostile values in arguments, environment, entry and paths: the 20 without a control character never change the directive set and decode back exactly; the one with a newline is refused, as are seven single control characters tested separately.
    - Socket-level tests: accepted unit and profile requests, a verification failure, and `rerender` against a narrowed approval.
    - The real verifier is tested against the host's `systemd-analyze`.
    - A manual test (`cargo test -p kbi-apply --test render -- --ignored`) loads the 20 hostile renderings into the user manager and reads back over D-Bus what systemd parsed. It passes on Debian 13 with systemd 257. This answers ADR-0008's verification item on quoting for `ExecStart=`, `Environment=` and bind paths; that `verify` runs inside kbi-apply's sandbox remains for the live run.
21. **Left for later phases:**
    - `shim.toml`, egress instances and `egress.toml` (Phase 8);
    - enabling and restarting units (item 7);
    - the generated catalog (Phase 4b section 7);
    - removing the old templates (item 12).

### 4a section 5: packages

**Root's decisions in the scope check** (2026-11-30 and 2026-12-01) are recorded in **ADR-0043**, before coding: POSIX ustar and pax only, with the pax keys GNU tar and Python write accepted and ignored; `git archive`'s comment-only global header; `.` components dropped; the descriptor read with `recvmsg` and only with `stage-package`; one request at a time, with a 30-second archive read timeout; quarantine entries named by hex and unpacked in a private staging directory; expiry swept on every stage request; no output record for packages, and a removal function limited to `packages/<server>/<hex>/`; `result` in audit records; Phase 4a's root-only checks in section 10.

Decisions made while building the section are recorded in **ADR-0044**, committed with it. The list below is the working record; where it and ADR-0044 differ, the ADR is right.

1. **Link targets climb only at their start** (narrows ADR-0010 d9). Checking each link lexically on its own is not enough: `sub/up -> ..` and `s -> sub/up/..` each stay inside lexically, but `s` reaches the package's parent at run time. With every `..` before the first name, each climb is through real directories kbi-apply created.
2. **Control characters** are refused in paths and link targets.
3. **Limits** apply to normalized paths; link targets are at most 255 bytes; the stream limit is 2 GiB; pax headers are at most 8 KiB.
4. **Strict headers:** the checksum is verified; numeric fields are strict octal; base-256 is refused; times, owners and device fields are not read.
5. **The end marker** (two zero blocks) is required; a zero block before a header, or a missing or half marker, rejects the archive.
6. **Entries:** type `7` refused; a file or link named like a directory refused; a directory or link with content refused; `./` accepted only as a directory and not counted; sizes checked from headers before content is read.
7. **Durability and safety:** one `syncfs` before the rename into quarantine; directory syncs after renames; `renameat2` with `RENAME_NOREPLACE`; quarantine and packages set to 0755 on every use; `O_PATH` descriptors refused.
8. **Replies:** stage returns `digest`, `entries`, `bytes`, `existing`, `swept`, `notes`; a sweep failure is a note; install returns `installed` and `existing`.
9. **Sweep and removal:** the sweep touches only `.staging-*` and 64-hex names; removal descends at most 64 levels, refuses mount points by device and mount ID, and leaves an emptied `packages/<server>`.
10. **Protocol:** both sockets read with `recvmsg`, one frame at a time; at most four descriptors per frame, more closes the connection; descriptors are close-on-exec; `call_with_fd` in the protocol crate; staging on a blocking thread under the lock.
11. **Tests:** archives from GNU tar (pax, ustar, `-C dir .`), Python and `git archive`; 38 hostile archives; limits, modes, digest, restaging, sweep, pipes, timeouts, descriptor kinds, install and removal; a separate test binary for the umask; socket-level staging, install, the audited digest and refused descriptors. 393 tests pass in CI, up from 363.

**Found while testing:**
- A pax test case in `tar.rs` expected `12 path=abc\n` to be rejected as a length mismatch; it is exactly 12 bytes and valid. The test was wrong, not the reader; it now checks `13 path=abc\n`, and that the exact length is accepted.
- Review found that `quarantine` and `packages` took their mode from the umask (0700 under umask 077). They are now set to 0755 explicitly; the umask test fails without the fix (it was run both ways).

