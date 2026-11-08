# systemd behaviour checks

`systemd-behaviour.sh` checks the systemd behaviour the design depends on
(architecture.md Appendix A). Run it as root in a disposable VM:

    sudo KBI_SPIKE_DISPOSABLE=1 bash scripts/spikes/systemd-behaviour.sh

## Runs so far

| Date | Host | systemd | Result |
|---|---|---|---|
| 2026-11-08 | Debian 13 (trixie), Qubes disposable VM | 257.13 | 8 passed, `userdb-dropins` failed (nss-systemd unconfigured, systemd-userdbd inactive), `resolver-allow` skipped (systemd-resolved inactive). Recorded in ADR-0022. |

## Still to run

Only a Debian 13 host has been available so far. Before relying on the
following, run the script on a host that has them:

- **Fedora** (or another distribution with systemd-userdbd and nss-systemd
  enabled by default): whether the userdb back end works out of the box there
  (ADR-0022 d5).
- **A host running systemd-resolved**: the `resolver-allow` check, which
  direct-mode servers with `resolver: system` depend on (ADR-0012 d8). Needed
  before Phase 8.
