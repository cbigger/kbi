# ADR-0022: systemd verification results, shadow-utils as the default account back end, and the minimum wire budget

Date: 2026-11-08
Status: Proposed
Amended by: ADR-0024 (the resolver check is required, not skippable); ADR-0041 (the Fedora run is dropped)
Amends: ADR-0009 d14 and d15 (account back end and its detection), ADR-0010 d3 (ownership table rows for accounts), ADR-0013 d8 (minimum wire-name budget), ADR-0014 d14 (kbi-apply writable paths); architecture.md Revision 3 sections 3.4, 6.1, 6.2, 9.3, 11 and Appendix A
Source: results of `scripts/spikes/systemd-behaviour.sh` in a disposable Debian 13 VM (systemd 257.13); design review following the results; the wire-name edge case found while implementing `kbi-names`

## Context

**Verification run.** The systemd behaviours Phases 1 to 4 depend on were checked with `scripts/spikes/systemd-behaviour.sh` in a disposable Qubes VM running Debian 13 (trixie) with systemd 257.13. Eight checks passed, `userdb-dropins` failed, and two reported observations. The environment showed:

- `passwd: files` in `nsswitch.conf`, so nss-systemd is not configured;
- `systemd-userdbd` and `systemd-resolved` inactive.

An earlier report from another Debian 13 VM showed `passwd: files systemd`, also with systemd-userdbd inactive. Drop-ins did not resolve there either.

**Why the userdb check failed.** Drop-in records in `/etc/userdb/` are served by systemd-userdbd and reach ordinary programs only through nss-systemd. Debian ships systemd-userdbd as a separate package, `systemd-userdbd`, which is not installed by default, and it does not always configure nss-systemd. ADR-0009 d15 selects the userdb back end whenever nss-systemd is enabled. On a host like the earlier one, it would choose userdb, and the accounts KBI created would silently fail to resolve.

**The preference for userdb.** ADR-0009 preferred userdb because kbi-apply would need write access only to `/etc/userdb/`, and one file per record fits kbi-apply's hash-and-own model. Weighed against the design principles, the preference is wrong as a default:

- Shadow-utils tools do not see userdb accounts. `usermod -aG` fails with "user does not exist", and `gpasswd` cannot see a `kbi-server-*` group defined in userdb. Root would have to edit JSON records by hand, which contradicts "root is root" and "follow Linux conventions" (architecture.md 1.4). It also contradicts the README's description of granting access with ordinary tools.
- Adopted login accounts already live in `/etc/passwd`. Their KBI memberships would sit in a second account system.
- The narrower write scope is defence in depth inside a root helper whose inputs are typed requests from authenticated peers. It is not a boundary against a non-root threat.

**Wire budget.** ADR-0013 d8 sets the minimum wire-name budget to 32, so every server name leaves room for a mapped name. The collision fallback (ADR-0013 d5) uses a 12-character hash. With a 20-character server name it needs 20 + 2 + 12 = 34 characters even with no readable part. At a budget of 32 or 33, the fallback cannot fit, and the tool would be excluded, contrary to ADR-0013's rule that no tool is excluded.

## Decision

### Verification results

1. The following checks are recorded as verified on Debian 13 with systemd 257, as reported from the run:
   - two sockets delivered to one service through `Sockets=` with their descriptor names (ADR-0012 d12);
   - a socket from a 0700 root directory, bound into the unit's `RuntimeDirectory=`, reached by a static service account and by a dynamic user, and unreachable without the bind (ADR-0012 d1, ADR-0020);
   - `ProtectHome=tmpfs` with `BindPaths=` of the account's home: only that home is visible, and it is writable (ADR-0014 d11);
   - `User=%i` template instances, and an instance-specific unit file taking precedence over the template (ADR-0011 d11, ADR-0014 d12);
   - Ring 2 mounts: `TemporaryFileSystem=/var:ro` with `StateDirectory=`, a package bind and `PrivateUsers=yes` under a static account (ADR-0012, ADR-0020).
2. Two checks report observations rather than pass or fail:
   - **State-directory ownership.** When a unit's `User=` changed from one static account to another, systemd re-owned the existing `StateDirectory=`, both the top-level directory and a nested file. Ownership is adjusted recursively, so a kept state directory serves a reinstalled server's new account. ADR-0020 d11's explicit reassignment remains as a safeguard.
   - **Resolver access.** Skipped, because systemd-resolved was inactive. It stays open in Appendix A (ADR-0012 d8).
3. The checks remain in `scripts/spikes/systemd-behaviour.sh` and are run again on each target distribution and systemd version before release.

### Account back end

4. Shadow-utils is the default account back end. Agent accounts, server accounts (ADR-0020), `kbi-server-*` groups and memberships are ordinary `/etc/passwd`, `/etc/group` and `/etc/shadow` entries, managed by kbi-apply with the standard tools. Root can manage them with the same tools.
5. Userdb is an option root chooses at platform install. The installer offers it only when both conditions hold:
   - `systemd` is listed for `passwd` and `group` in `nsswitch.conf`;
   - `systemd-userdbd.socket` is installed and active.

   The installer reports which back end it chose and why. A Debian package of KBI may recommend `systemd-userdbd`, but does not require it.
6. Kbi-apply's unit, for both `kbi-apply.service` and `kbi-apply-boot.service`, has by default `ReadWritePaths=/etc /var/lib/kbi /home`, as shadow-utils requires. With the userdb back end, platform install narrows it to `/etc/userdb /etc/systemd/system /etc/kbi /var/lib/kbi /home`. `apply.toml` records the choice as `[accounts] backend = "shadow" | "userdb"`, with `shadow` as the default.
7. The ADR-0010 ownership table's account rows read "accounts and memberships: kbi-apply, through the configured back end (shadow-utils by default)".

### Minimum wire budget

8. The minimum `max_wire_name` is 34, so that the 12-character collision fallback fits alongside any valid server name. The kernel refuses a configured value below 34. The default stays 64.

## Consequences

- Agent and server accounts behave like every other account on the host. `usermod`, `gpasswd`, `id` and scripts reading `/etc/passwd` all work with them.
- Kbi-apply has write access to `/etc` by default. This is accepted: kbi-apply is root, and its inputs are typed and checked.
- Hosts that prefer userdb can still use it. The installer no longer selects it where it cannot work.
- No tool is ever excluded because of the wire budget.
- `kbi-names` sets `MIN_WIRE_NAME = 34`. The README and architecture.md sections 3.4, 6.1, 6.2, 9.3 and 11 and Appendix A change accordingly.

## Alternatives considered

- **Keep userdb as the default with the stronger detection rule.** Rejected. Detection prevents silent failure, but userdb accounts still do not work with shadow-utils tools, which contradicts the Linux-convention principle.
- **Install systemd-userdbd automatically.** Rejected. It changes the host's account infrastructure as a side effect of installing KBI.
- **Keep the minimum at 32 and use as many hash characters as fit in the collision case.** Rejected. It adds a variable-length rule and weakens collision resistance exactly where it matters.
- **Keep the minimum at 32 and report an error.** Rejected. A tool would be excluded.

## Verification needed

- Run `scripts/spikes/systemd-behaviour.sh` on Fedora, to record whether nss-systemd and systemd-userdbd are active there by default, and to check resolver access with systemd-resolved running.
- On a Debian host with `systemd-userdbd` installed and its socket active, confirm that the userdb check passes. This would confirm userdbd's absence as the cause.
