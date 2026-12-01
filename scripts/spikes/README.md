# systemd behaviour checks

`systemd-behaviour.sh` checks the systemd behaviour the design depends on
(architecture.md Appendix A). Run it as root in a disposable VM:

    sudo KBI_SPIKE_DISPOSABLE=1 bash scripts/spikes/systemd-behaviour.sh

## Runs so far

| Date | Host | systemd | Result |
|---|---|---|---|
| 2026-11-08 | Debian 13 (trixie), Qubes disposable VM | 257.13 | 8 passed, `userdb-dropins` failed (nss-systemd unconfigured, systemd-userdbd inactive), `resolver-allow` skipped (systemd-resolved inactive; a failure under ADR-0024). Recorded in ADR-0022. |

## Still to run

Only a Debian 13 host has been available so far. Before relying on the
following, run the script on a host that has them:

- **A Debian host with `systemd-userdbd` installed** and its socket active:
  the `userdb-dropins` check, which only matters for the optional userdb
  account back end (ADR-0022 d5, ADR-0041).
- **A host running systemd-resolved**: the `resolver-*` checks. systemd-resolved
  is a platform requirement (ADR-0024): every egress proxy resolves through its
  stub at `127.0.0.53`. These checks fail on a host without it and must pass
  before Phase 8. On Debian: `apt install systemd-resolved`; in a Qubes VM, also
  `resolvectl dns eth0 10.139.1.1 10.139.1.2` if `resolvectl status` shows no
  DNS servers.
