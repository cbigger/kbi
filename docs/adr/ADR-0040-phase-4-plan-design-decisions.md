# ADR-0040: Phase 4 plan design decisions 3 to 8

Date: 2026-11-17
Status: Proposed
Amended by: ADR-0043 (d1)
Source: docs/plans/phase-4-plan.md, "Design decisions" 3 to 8, accepted by root as proposed on 2026-11-11; recorded as an ADR at root's instruction that every decision gets one (docs/plans/README.md, item 5)

## Context

The Phase 4 plan put eight design decisions to root. Decisions 1 and 2, kbi-apply's YAML rule and the generated catalog, are recorded in ADR-0027. Decisions 3 to 8 were accepted as proposed and recorded only in the plan. This ADR records them.

## Decision

1. **Phase 4 is split into 4a and 4b** (plan decision 3). Each half has its own decisions log and live checks, and the numbering stays Phase 4 (ADR-0025 d1).
   - **4a, kbi-apply's core:** the protocol, outputs, rendering and packages, root-only machinery testable almost entirely in the test suite.
   - **4b, accounts and integration:** accounts and agent records, the kernel's control socket and catalog, `kbi agent`, and `kbi platform install`. This is what makes kbi-apply visible to agents and root, and what the live checks exercise.
2. **The tar reader is KBI's own** (plan decision 4): a small ustar and pax reader that accepts only what ADR-0010 d9 allows. It is root-run parsing of untrusted input, so its whole surface stays small, auditable and fuzzable. The `tar` crate is general-purpose, and its permissiveness would have to be filtered afterwards.
3. **Fuzzing in Phase 4 means hostile fixtures in the test suite** (plan decision 5): hostile request fields, hostile archives and malformed messages, run in CI. Coverage-guided fuzz targets, which need a nightly toolchain, are Phase 14.
4. **Control-socket messages** (plan decision 6) are newline-delimited JSON, one-way and small: `agent-changed {user}`, `agent-removed {user}` and `server-changed {server}`. The kernel maps a user to a UID through NSS, off the router. `kbi agent refresh` sends `agent-changed` directly, since root can open the socket.
5. **Shadow-utils is driven by its own tools** (plan decision 7): `useradd`, `usermod`, `gpasswd`, `groupadd` and `userdel`, run by kbi-apply with fixed argument lists and validated names, never through a shell. Their own locking applies.
6. **Testing without root** (plan decision 8). kbi-apply's functions take their target directories, and the UID treated as root on the admin socket, as parameters. The test suite points them at temporary directories and exercises the real code. This is not a running mode: the installed binary always uses the fixed paths and runs as root (ADR-0026 d4). What cannot be done unprivileged is checked live in a VM:
   - creating accounts with `useradd` and `gpasswd`;
   - root ownership of files (the tests check modes);
   - `daemon-reload` against the real systemd;
   - the sockets' peer rules end to end. The rule itself is tested as a function of UID and groups.

## Consequences

- Phase 4 is reviewed and verified in two halves.
- The package reader and kbi-apply's account handling stay small and contain no shell.
- Coverage-guided fuzzing waits for Phase 14, and hostile fixtures cover the same inputs meanwhile.

## Alternatives considered

- **The `tar` crate** (decision 2): rejected for its general-purpose permissiveness.
- **Coverage-guided fuzzing now** (decision 3): deferred, because it needs a nightly toolchain.
