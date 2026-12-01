# Briefing: the work remaining after Phase 4a

Date: 2026-11-17; updated 2026-12-01, when Phase 4a was completed
For: a new session with no conversation history. Read `docs/plans/README.md` first: it is the working standard and is not optional. Then read `docs/plans/phase-4-plan.md`, whose section logs and ADRs (ADR-0029 to ADR-0032, ADR-0043, ADR-0044) record Phase 4a. `docs/plans/handoff-phase-4a-section-4.md` is kept as a record of that section's handoff.

## How to use the documents

- **`docs/adr/README.md`** sets the order of authority:
  - the decision register, `docs/adr/kbi-decision-register.md`, decides what is in force;
  - an ADR records why. Check its `Amended by:` and `Superseded in part by:` header lines before relying on a decision in it;
  - `docs/architecture.md` (Revision 3) is the synthesis;
  - each phase follows its own `docs/plans/phase-N-plan.md`.
- **Implementation-level decisions** up to Phase 3, kept first in register section 26 (items 1 to 33) and each phase plan's decisions log, are all recorded as ADRs: ADR-0033 to ADR-0039, and ADR-0042 for items 1 to 16. From Phase 4 on, every decision is recorded in an ADR, one per section (ADR-0029 to ADR-0032 for Phase 4a sections 1 to 4); see `docs/plans/README.md`, items 5 and 8.
- **Phase content** is in architecture.md section 15, as amended by ADR-0025. Phase numbers are kept; merged phases point elsewhere.
- **Every phase starts with a plan document** drawn from the register and approved by root before any code (ADR-0025 d9).

## What exists

| Component | State | Where |
|---|---|---|
| Kernel: router and driver | Phases 1 to 3 complete: routing, names and URIs, listings and cache, tiers and meta-tools, lifecycle, logging, failure diagnosis, permission refresh and revocation | `kernel/`; architecture.md 2 (source tree), 7, 12, 13 |
| `kbi` CLI | `connect` and `server reset` only | `cli/` |
| core-fs | Read tools only: `read_file`, `list_directory`, SKILL.md | `servers/core-fs/` |
| kbi-apply | Phase 4a complete: protocol, outputs, checks, rendering and packages | `apply/`, `crates/kbi-apply-protocol/` |
| Shared crates | `kbi-names`, `kbi-manifest`, `kbi-tiers`, `kbi-server`, `kbi-apply-protocol` | `crates/` |
| policy, registry | Old Revision 2 code, compiled but not yet reworked | `servers/policy/`, `servers/registry/` |
| agent-gateway, sampling | Empty placeholders | `servers/` |
| kbi-shim, kbi-egress | Not started | — |
| Live checks | `phase2.py` and `phase3.py`, both passing on Debian 13 | `scripts/live/` |

## Phase 4 (in progress): kbi-apply

**Plan:** `docs/plans/phase-4-plan.md`. Its design decisions are settled: 1 and 2 in ADR-0027; 3 to 8 accepted as proposed.

### 4a: kbi-apply's core

- **Section 4, rendering:** done; its decisions are in the Phase 4 plan's log. Root's answers there also settle the syscall groups, Ring 0 capabilities (ADR-0028) and the package-directory naming.
- **Section 5, packages:** done (ADR-0043 for root's decisions, ADR-0044 for the build's). 4a's root-only checks run in section 10 (ADR-0043 d15).

### 4b: accounts and integration

The plan's sections 6 to 10.

- **Section 6, agent records and accounts.**
  - Sources: ADR-0009 d2 to d8 and d13 to d16; ADR-0011 (names, adoption, UIDs, homes); ADR-0014 d10, d14; ADR-0020 d2, d9 to d11 (server accounts); ADR-0022 d4 to d7; architecture.md 9 and 10.2.
  - Two account back ends: shadow-utils (the default), driven by its tools with fixed argument lists (design decision 7), and userdb.
  - `kbi-apply-boot.service` runs `kbi-apply --apply-records`; `main.rs` currently refuses that argument.
- **Section 7, the kernel's control socket and catalog.**
  - Sources: ADR-0009 d12; ADR-0025 d4; ADR-0027 d3 to d6; architecture.md 9.6.
  - The kernel accepts uid 0 peers on `kernel-control.sock`, descriptor name `control`. `kernel/src/main.rs` currently ignores that socket.
  - Messages are one-way JSON lines (design decision 6): `agent-changed {user}` and `agent-removed {user}`, which lead to `RefreshPermissions` through Phase 3's path in `kernel/src/router/refresh.rs`; and `server-changed {server}`, which re-reads `catalog.json`.
  - kbi-apply writes the catalog from approval records.
  - The kernel's catalog source today is `kernel/src/driver/startup.rs::shipped_catalog`.
- **Section 8, `kbi agent` commands.**
  - Sources: ADR-0009 d3, d5; architecture.md 14, the CLI reference.
  - Commands: `add`, `grant`, `revoke`, `grant-exec`, `revoke-exec`, `allow-path`, `deny-path`, `remove`, `refresh`.
  - The CLI writes `/etc/kbi/agents/<user>.toml` and asks kbi-apply over `admin`, using `kbi_apply_protocol::call`.
- **Section 9, `kbi platform install`.**
  - Sources: ADR-0025 d4; ADR-0024; ADR-0022 d5, d6; ADR-0010; architecture.md 3.10 and 6.2 (`apply.toml`).
  - It applies sysusers and tmpfiles, chooses the back end, writes `apply.toml`, enables `kbi.target`, and runs the requirement checks.
- **Section 10, live checks.**
  - `scripts/live/phase4.py`, built on `common.py`.
  - Debian needs `apt install systemd-resolved` for platform install's check, and possibly `resolvectl dns eth0 10.139.1.1 10.139.1.2` in a Qubes VM.
  - Run the systemd spike's resolver checks there too (Appendix A; `scripts/spikes/`).

**At the end of Phase 4,** do the closing review in `docs/plans/README.md` items 9 to 11. Root wants the clean-build VM test then, not before.

## Phases 5 to 14

Each line names its sources. "Arch" means architecture.md.

- **Phase 5, per-agent core-fs.**
  - Sources: Arch 3.5 and 15; ADR-0003, ADR-0014 d10 to d13, ADR-0016 (agent network); register section 20.
  - Add `write_file`, `execute_command`, `search_files` and `grep`. Kill a command's processes when its call is cancelled; Phase 3's exec revocation already sends `notifications/cancelled`.
  - kbi-apply renders the `50-kbi-agent.conf` drop-in (home binding, path grants), and the root agent's unsandboxed `kbi-core-fs@root.service`.
  - Network modes `none` and `full`.
  - Extend `scripts/live/phase3.py`'s exec check to see the gated tools appear.
- **Phase 6, agent-gateway.**
  - Sources: ADR-0019; ADR-0025 d5; Arch 7 and 8; register section 14.
  - The kernel side is done: meta-tools and the fallback instructions in `kernel/src/router/discovery.rs` and `instructions.rs`.
  - Build the server, and the kernel's profile request. The router holds an agent's `initialize` until the profile arrives, with a timeout and then the fallback.
- **Phase 7, policy, registry and the install flow.**
  - Sources: ADR-0010 d12 to d17; ADR-0015 d3, d9; ADR-0021 d1 to d3; ADR-0027 d2; Arch 3.3, 4, 10.5 to 10.8.
  - Rework policy, which builds typed requests, and the registry, which validates quarantine and serves the catalog.
  - `kbi install`, `update` and `uninstall`, with the review screen. The CLI fills the approval's `summary` and `skill_uri`.
  - Control sessions in the kernel, which this phase first needs (register section 23), for the install-time listing-cache fill.
- **Phase 8, transports and egress.**
  - Sources: ADR-0005; ADR-0012 d8, d14, d15; ADR-0016; ADR-0021 d4 to d12; ADR-0024; Arch 3.6, 3.8, 3.9.
  - Build `kbi-shim` (stdio children; HTTP sessions with the `MCP-Protocol-Version` header from the session's recorded revision; rotated tokens) and `kbi-egress` (DNS only through `127.0.0.53`).
  - kbi-apply renders egress units and `egress.toml`. `kbi server auth`.
  - **The systemd-resolved spike checks must pass on a host first** (ADR-0024 d5).
- **Phase 9, per-agent packages.**
  - Sources: ADR-0020 d12 to d16; Arch 3.11.
  - Catalog entries already carry the session cap; add instancing, so `kernel/src/router/mod.rs::target_for` routes per agent.
  - Enable and disable instances from agent records.
- **Phase 10:** merged into Phases 2 and 11 (ADR-0025 d6).
- **Phase 11, sampling and elicitation.**
  - Sources: ADR-0007 d10 to d22; ADR-0014 d7 to d9; ADR-0018 d7 to d11; Arch 5 and 13.2.
  - Write the relay in the router. The parked code in `kernel/src/sampling/` (profile, policy, budget) is kept and tested.
  - Also: cancellation of relayed requests, client capabilities advertised per session, and the sampling server's fallback.
- **Phase 12, operations tooling.**
  - Sources: Arch 15 and 14.
  - `kbi doctor`, including the platform requirements and the ownership table in `spec/file-ownership.json`; `kbi status`; `kbi server show --effective`; `kbi trace`; `kbi inspect`.
- **Phase 13, tasks:** deferred; not advertised (ADR-0018 d3).
- **Phase 14, hardening.**
  - Coverage-guided fuzzing of the JSON-RPC parser, tar reader, renderer and encoders, shim and egress.
  - A security review.
  - Verification of Appendix A on the target systemd.

## Known gaps and open items to carry

- **Register section 24:** open items carried forward. Examples: sampling confirmation, whether budgets persist, and per-tool gates for write and exec.
- **Settled in section 4** (Phase 4 plan, section 4 log): the syscall-group set stays empty; capabilities are refused at Ring 2 only (ADR-0028 d3); package directories are named by the digest's hex part.
- **Direct-mode ports are not enforced by units.** See `docs/notes/firewall-and-direct-mode-ports.md` for a later firewall component.
- **Carried from section 4:** `units/templates/` and policy's `unit_gen.rs` go together in Phase 7; enabling and restarting server units is to be planned with the install flow; `shim.toml` and the HTTP request fields are Phase 8.
- **`spec/sampling-profile-schema.json` is empty.** Fill it by Phase 11.
- **Appendix A:** what is verified and what is not.
  - Verified: template socket activation, per-agent socket directories, and most ADR-0022 items.
  - Still to run: the systemd-resolved checks, which are mandatory before Phase 8 (ADR-0024); and the userdb check on a Debian host with `systemd-userdbd` installed, which matters only for the optional userdb back end (ADR-0041).
- **Known limitation, Phase 4 section 2 log item 9:** a partially failed multi-file write leaves unrecorded files, which are saved aside on the next apply. Root accepted it for now.
