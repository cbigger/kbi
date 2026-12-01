# ADR-0024: systemd-resolved is a platform requirement

Date: 2026-11-09
Status: Proposed
Amended by: ADR-0041 (the note on Fedora in Consequences)
Amends: ADR-0012 d8 (resolver access described as an option); ADR-0022 (the resolver check recorded as skipped); architecture.md Revision 3 sections 3.7, 3.8 and Appendix A, and the README's requirements
Source: review of the open spike items after Phase 1

## Context

Every outbound connection from a server or an agent goes through a kbi-egress instance (ADR-0005, ADR-0016, ADR-0021). The proxy resolves hostnames itself, and its unit denies the loopback and private ranges as defence in depth (ADR-0012 d14, d15). The unit's only DNS allowance is `IPAddressAllow=127.0.0.53/32`, the systemd-resolved stub.

ADR-0012 d8 described resolver access as an option of direct network mode (`resolver: system | none`), and said that without systemd-resolved, direct-mode servers use literal addresses. That framing hid a dependency. On a host without systemd-resolved, `/etc/resolv.conf` usually names a router or LAN resolver (for example `192.168.1.1`, or `10.139.1.1` in a Qubes VM). These addresses fall in the denied ranges, so the proxy cannot resolve any hostname. Without systemd-resolved, none of the following work:
- proxied servers;
- remote HTTP servers;
- agent network grants;
- the sampling server's egress.

The verification run in ADR-0022 recorded the resolver check as skipped because systemd-resolved was inactive. It should have failed.

Allowing whatever nameservers `/etc/resolv.conf` names instead was considered and rejected (see Alternatives considered).

## Decision

1. systemd-resolved is a platform requirement, like systemd itself. The platform needs:
   - `systemd-resolved` active, with its stub listener on `127.0.0.53` (the default, `DNSStubListener=yes`);
   - `/etc/resolv.conf` served by the stub, that is, the stub configuration resolved installs (`stub-resolv.conf`).
2. Platform install checks both requirements and refuses to install if either is unmet. The error names the missing piece and how to fix it, for example `apt install systemd-resolved` on Debian. `kbi doctor` checks the same requirements.
3. kbi-egress sends its DNS queries to `127.0.0.53` directly. It does not read `/etc/resolv.conf`. The unit's `IPAddressAllow=127.0.0.53/32` remains its only DNS allowance.
4. Direct network mode keeps `resolver: system | none`, default `none`. It now controls only whether a direct-mode server may use DNS. With `system`, kbi-apply adds `IPAddressAllow=127.0.0.53/32`, and the server's C library resolves through the stub named in `/etc/resolv.conf`. With `none`, the server uses literal addresses.
5. The resolver check in `scripts/spikes/systemd-behaviour.sh` fails when systemd-resolved is inactive, or when `/etc/resolv.conf` does not use the stub. It must pass on a target host before Phase 8.

## Consequences

- Network features have one known DNS path, at one fixed loopback address, which the egress deny table can permit without opening the LAN.
- Debian hosts need the `systemd-resolved` package. Fedora and Ubuntu enable it by default.
- In a Qubes VM, resolved may also need the Qubes DNS servers set as its upstream: `resolvectl dns <interface> 10.139.1.1 10.139.1.2`.
- Hosts that use another local resolver, such as dnsmasq or unbound on `127.0.0.1`, are not supported.

## Alternatives considered

- **Allow the nameservers from `/etc/resolv.conf` in each egress unit.** Rejected:
  - kbi-apply would need to re-render units whenever DHCP or a network change rewrites the file;
  - LAN resolver addresses fall in the ranges the deny table exists to block.
- **Make resolved optional and fall back to literal addresses.** Rejected. Proxied mode exists so that root approves hostnames, and it cannot work without resolution.
- **Bundle a resolver in kbi-egress that queries public DNS directly.** Rejected. It would bypass the host's DNS configuration, including split DNS and VPN resolvers, which root expects to apply.
