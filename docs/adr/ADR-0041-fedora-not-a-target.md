# ADR-0041: Fedora is not a target distribution

Date: 2026-11-30
Status: Proposed
Amends: ADR-0022 (the Fedora run under "Verification needed"); ADR-0024 (the note on Fedora in its Consequences); architecture.md Revision 3 Appendix A, the README's requirements, scripts/spikes/README.md
Source: root's instruction, 2026-11-30

## Context

ADR-0022 listed a run of `scripts/spikes/systemd-behaviour.sh` on Fedora under "Verification needed". Its purpose was narrow: to record whether nss-systemd and systemd-userdbd are active there by default, which decides whether the optional userdb account back end (ADR-0022 d5) works out of the box. Shadow-utils is the default back end (ADR-0022 d4), so the run never bore on the default path. The run was later folded together with the mandatory systemd-resolved checks (ADR-0024) in the spike README, Appendix A and the remaining-phases briefing, which made an optional check read like a required one.

Root does not use Fedora and does not want the project to target it, even as an alternative. Fedora support is better left to contributors who know the distribution, and dropping it keeps the project's verification work smaller.

## Decision

1. Fedora is not a target distribution. The project does not run its spike or live checks on Fedora, and its documents give no Fedora-specific instructions or claims. Support for Fedora is left to contributors who know it.
2. The Fedora run under ADR-0022's "Verification needed" is dropped. The userdb back end is verified by the other check ADR-0022 already lists: on a Debian host with `systemd-userdbd` installed and its socket active, the `userdb-dropins` check passes.
3. The note in ADR-0024's Consequences that Fedora enables systemd-resolved by default is not repeated in KBI's documents.

## Consequences

- Debian 13 remains the distribution every check runs on, as it has been so far. ADR-0022 d3's rule, that the checks run again per target distribution before release, is unchanged; Fedora is simply not one.
- The systemd-resolved checks stay mandatory before Phase 8 (ADR-0024 d5). They are unaffected by this decision.
- The userdb back end and the installer's detection rule (ADR-0022 d5) are unchanged.
- This ADR decides nothing about other distributions.

## Alternatives considered

- **Keep the Fedora run as an optional item.** Rejected by root: no Fedora host is available or wanted, and an open item that will not be done misleads later sessions.
