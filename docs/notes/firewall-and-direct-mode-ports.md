# Note: direct-mode ports are not enforced, and a firewall component

Date: 2026-11-17
Status: a note for a later version (root suggests v0.99 or v1.01). It is not a decision record and changes no ADR.
Found during: the scope check for Phase 4a section 4 (rendering)

## The problem

In direct network mode, root approves address ranges and ports (approval record `network.destinations` and `network.ports`; ADR-0005 d6, ADR-0012 d8 and d9). kbi-apply checks a request's ranges and ports against the approval (Phase 4a section 3), and renders the ranges into the unit:

```ini
IPAddressAllow=127.0.0.1/32 ::1/128
IPAddressDeny=any
```

The ports cannot be rendered. No systemd unit directive filters the destination port of an outgoing connection:

- `IPAddressAllow=` and `IPAddressDeny=` filter addresses only;
- `SocketBindAllow=` and `SocketBindDeny=` cover `bind()`, not `connect()`;
- `RestrictNetworkInterfaces=` covers interfaces only.

(Checked against `systemd.resource-control(5)` for systemd 257.)

So a server approved for `127.0.0.1/32` port 5432 can connect to **every port on localhost**. On a desktop that can include other databases, development servers and local admin interfaces. A server approved for a LAN address can reach every service on that host.

What is still enforced:
- addresses, by the unit's IP filter;
- ports in proxied mode, because kbi-egress checks each `host:port` against its allow-list;
- Ring 2, which has no network at all.

Until something enforces them, the ports in a direct-mode approval are informational. The install review should not imply otherwise. kbi-apply keeps checking them against the approval, so they stay approved data, ready for enforcement.

## The direction root prefers: nftables

A KBI-owned nftables table, with rules derived from approval records:

- **Shared servers** run as their own static account, `kbi-mcp-<name>` (ADR-0020), so rules can match the socket's owner with `meta skuid`. For postgres, a sketch (not tested):

  ```
  table inet kbi {
      chain output {
          type filter hook output priority filter; policy accept;
          meta skuid "kbi-mcp-postgres" ip daddr 127.0.0.1/32 tcp dport 5432 accept
          meta skuid "kbi-mcp-postgres" ip daddr 127.0.0.1/32 drop
          meta skuid "kbi-mcp-postgres" ip6 daddr ::1/128 tcp dport 5432 accept
          meta skuid "kbi-mcp-postgres" ip6 daddr ::1/128 drop
      }
  }
  ```

  Addresses outside the approved ranges are already refused by the unit's `IPAddressDeny=any`. The resolver stub (`127.0.0.53`, port 53) must stay reachable for `resolver: system`.
- **Per-agent servers** run as the agent, so a rule on the agent's UID would also catch the agent's other processes. systemd's `NFTSet=cgroup:inet:kbi:<set>` adds a unit's control-group ID to an nftables set while the unit runs, and rules match it with `socket cgroupv2 level N @<set>`. The level depends on where template instances sit in the slice tree, which is to be checked.
- Loopback traffic passes the output hook, so localhost grants are covered. UDP needs the same rules as TCP.

## Costs and open points

- nftables becomes a platform requirement, checked by platform install and `kbi doctor`.
- kbi-apply's own unit has `PrivateNetwork=yes`, so it cannot change the host's rules. It needs a unit change or a small helper.
- The table is a new kind of derived host state. It needs one writer, a recorded hash like other outputs, and loading at boot before servers start. `systemctl daemon-reload` refills `NFTSet=` sets if the rules are reloaded.
- Coexistence with firewalld, ufw and other nftables users: KBI keeps to its own table and never touches others. If its table is flushed (`nft flush ruleset`), ports become unenforced again, though addresses stay enforced by the units. `kbi doctor` could detect this.
- `meta skuid "<name>"` is resolved when the rules are loaded, so the server account must exist first.

## Other places a firewall component could help

Candidates, to be weighed when the component is designed:
- direct-mode ports for shared and per-agent servers (this note);
- agents with `network: full` (ADR-0016), which today have unrestricted network access: a per-agent address and port policy;
- a port backstop for egress instances, behind kbi-egress's own `host:port` checks;
- one place to log refused connections.

## References

ADR-0005 d6 and d7; ADR-0012 d8, d14 and d15; ADR-0016; ADR-0020 d2 and d13; ADR-0021 d9 to d12; ADR-0024. Phase 4 plan, section 4 decisions log.
