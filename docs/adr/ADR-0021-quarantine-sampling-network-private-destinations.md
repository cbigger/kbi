# ADR-0021: Quarantine access, the sampling server's network, and approved private destinations

Date: 2026-11-05
Status: Proposed
Amended by: ADR-0043 (d1)
Amends: ADR-0010 d3, d9 and d12 (quarantine modes and registry access); ADR-0012 d14 and d15 (private destinations against the unit-level deny list); ADR-0016 d3 (agent egress private destinations); ADR-0017 d9 (sampling degraded mode); architecture.md Revision 3 sections 3.3, 3.6, 10 and Appendix A
Source: kbi-decision-register.md section 27, items 1 to 3

## Context

Compiling the decision register exposed three gaps between the ADRs.

**The registry cannot read quarantine.** ADR-0010 unpacks staged archives into `/var/lib/kbi/quarantine/<digest>/` with mode 0700 root. It has the registry, an unprivileged service, read the manifest from there through a read-only mount. A bind mount shows the same permissions, so the registry cannot enter the directory.

**The sampling server's network has no source.** The sampling server reaches LLM providers for fallback sampling. Revision 2 placed it behind `kbi-egress@sampling`. The egress allow-list is a kbi-apply output rendered from a typed request checked against an approval record, and a shipped system server has no approval record. Local model servers, such as one on `http://localhost:11434`, need direct loopback access instead, because proxied mode is HTTPS-only and refuses loopback.

**Approved private destinations are blocked at the unit level.** Kbi-egress refuses non-public addresses unless the approval names the destination (ADR-0012 d14). The egress unit's `IPAddressDeny=` mirrors the same ranges as a kernel-enforced backstop (d15). An approved destination such as `nas.local:8443` resolving to `192.168.1.20` passes the proxy's check and is then blocked by the unit. `IPAddressAllow=` needs addresses, and resolving hostnames at render time was rejected by ADR-0005 because addresses change.

## Decision

### Quarantine is readable

1. Quarantine directories are mode 0755: both `/var/lib/kbi/quarantine/` and each `<digest>/` entry. Unpacked files keep the modes normalized by ADR-0010 d9: 0644, or 0755 for executables. Everything is owned by root.
2. The registry reads staged packages directly by path. No mount is needed, because `ProtectSystem=strict` leaves `/var` readable. Staged content cannot change underneath it: it is root-owned and kbi-apply never modifies a staged entry.
3. A local user can read a staged package before root approves it. This is accepted. Installed packages are world-readable as well, and staged packages contain no secrets, because config and credentials are kept separately (ADR-0010 d4).

### The sampling server's network

4. `kbi sampling configure <provider> [--endpoint <url>]` writes an approval record for the sampling server at `/etc/kbi/approvals/sampling.yaml`. It holds:
   - for a remote HTTPS provider, `network.mode: proxied` with the provider's `hosts`;
   - for a local model server on loopback, `network.mode: direct` with the loopback destination and port.

   The command also writes the provider credential to `/etc/kbi/credentials/sampling/<provider>`. `sampling` is a shipped server name, so no package's approval record can collide with it.
5. The CLI carries a table of known providers (for example, `anthropic` maps to `api.anthropic.com:443`), which pre-fills hosts. Root may edit the record. The approval record is the source of truth, and the pre-filled values are only a convenience.
6. From that approval, kbi-apply renders:
   - in proxied mode, `/etc/kbi/generated/servers/sampling/egress.toml` for `kbi-egress@sampling`;
   - a drop-in for the shipped unit, `/etc/systemd/system/kbi-sampling.service.d/50-kbi-network.conf`. In proxied mode it adds the runtime directory and the egress socket binding, as in ADR-0012 d1. In direct mode it adds the loopback allowance (`PrivateNetwork=no`, `IPAddressAllow=` for the destination, `IPAddressDeny=any`).

   The shipped unit itself keeps `PrivateNetwork=yes`.
7. Without a configured provider, the sampling server has no network. Fallback sampling is unavailable, as in ADR-0017 d9's degraded mode, and `kbi status` says so.
8. The ADR-0010 ownership table gains a row for `kbi-sampling.service.d/50-kbi-network.conf`: written by kbi-apply, from the sampling approval record.

### Approved private destinations

9. A destination that resolves to an address in the non-public table (ADR-0012 d14) is approved together with an address range. The approval or agent record entry takes the form `{ host, port, range }`.
   - When root approves such a host, the CLI resolves it and proposes the single resolved address (`/32` or `/128`). Root may widen the range, for example to `192.168.1.0/24` for a device that receives its address from DHCP.
   - The same applies to hosts in an agent record for proxied agents.
10. Kbi-apply renders `IPAddressAllow=` for each approved range in a drop-in for the egress instance, `kbi-egress@<name>` or `kbi-agent-egress@<user>`. The unit-level deny list stays in place for everything else.
11. For such a host, the proxy requires the resolved address to fall within its approved range. Otherwise it refuses the connection with an error naming the host, the resolved address and the approved range, and audits it. `kbi doctor` reports approved private destinations whose current resolution falls outside their range.
12. Public destinations are unaffected. They remain hostname-only entries, as in ADR-0005.

## Consequences

- The install flow works as ADR-0010 describes, with the registry reading staged manifests directly.
- Fallback sampling has a defined, approved and audited network path, for remote APIs and for local model servers.
- Root can allow specific LAN destinations through the proxy without losing the unit-level backstop. A device that moves outside its approved range fails visibly.
- The approval and agent record schemas gain `{ host, port, range }` entries, and the sampling approval record.
- The CLI gains a provider table and the `--endpoint` option.

## Alternatives considered

- **Keep quarantine private and pass the manifest bytes to the registry through the CLI.** Not chosen. It adds an interface to protect content that becomes world-readable on install anyway.
- **A dedicated group for quarantine access.** Not chosen, for the same reason.
- **Give the sampling server full network access.** Rejected. It handles relayed prompt content from untrusted servers and holds the API key, and it would be the only component with unrestricted, unaudited network access.
- **Ship fixed provider hosts without an approval record.** Rejected as the mechanism, because KBI would track provider changes and custom endpoints would be unsupported. It is kept as a pre-fill convenience.
- **Drop the unit-level deny for private ranges.** Rejected. The proxy would become the only control against reaching the LAN or the host.
- **Re-render allow-lists when DNS changes.** Rejected as complex and racy.

## Verification needed

- Confirm that a drop-in adding `IPAddressAllow=` to an egress unit that already lists the deny table permits the approved range, and only that range.
- Confirm that the sampling server's network drop-in works on top of the shipped unit. Proxied mode needs the runtime directory and bind. Direct mode overrides `PrivateNetwork=`.
