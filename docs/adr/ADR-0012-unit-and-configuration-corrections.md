# ADR-0012: Unit and configuration corrections

Date: 2026-10-21
Status: Proposed
Amended by: ADR-0020 (d2); ADR-0021 (d14, d15); ADR-0024 (d8); ADR-0029 (d1)
Amends: architecture.md Revision 2 sections 3.3 (polkit rule), 3.5 (kbi-apply service), 3.6 (core-fs template), 3.7 (egress), 3.8 (postgres example), 3.9 (github example), 3.10 (sketchybot example), 4.1 and 4.2 (example manifests), 7 (tiers), and the unit-validation convention in section 3; ADR-0002 decisions 1 and 2; ADR-0005 decisions 6 and 7; the shipped `ring2.service.template`
Source: audit findings B1 to B6, B8 and B11 to B16 (kbi-audit-2026-10-20.md). B7 is resolved by ADR-0010, B9 by ADR-0009 and B10 by ADR-0008.

## Context

The units and configuration in Revision 2 contain defects that stop documented behaviour from working:

- proxied servers cannot reach their egress proxy;
- the flagship Ring 2 example will be killed at startup;
- direct-mode servers cannot resolve hostnames;
- the CI rule for unit validation cannot pass.

The remaining defects are smaller: an unneeded capability, a missing socket binding, an unnecessary kernel privilege, an incomplete address list, a misleading label, an unrecorded schema change, and stale comments.

These corrections concern the default sandboxes KBI renders for servers. None of them restricts root.

Unit examples in this ADR use the socket layout from ADR-0011 and the generated-file paths from ADR-0010.

## Decision

### Egress socket reachability (B1)

1. A proxied server's unit declares `RuntimeDirectory=kbi-mcp-<name>`, which systemd creates owned by the unit's user. The egress socket is bound inside that directory, whose parents are traversable:

   ```ini
   RuntimeDirectory=kbi-mcp-github
   BindReadOnlyPaths=/run/kbi/egress/servers/github.sock:/run/kbi-mcp-github/egress.sock
   ```

   The shim's proxy setting and the loopback relay (ADR-0005 decision 8) use `/run/kbi-mcp-<name>/egress.sock`. The egress socket itself is created with `SocketMode=0666`. Access stays limited because `/run/kbi/egress/servers/` is 0700 root, so the socket is reachable only through the bind mount in the one unit it belongs to.

### State directories with DynamicUser (B2)

2. Units with `DynamicUser=yes` never use `BindPaths=` for state. `StateDirectory=` alone provides writable state. The renderer from ADR-0008 has no template that emits `BindPaths=` together with `DynamicUser=yes`.

### Start-limit placement (B3)

3. `StartLimitIntervalSec=` and `StartLimitBurst=` are placed in `[Unit]` in every template and example, including the shipped `ring2.service.template`.

### Ring 2 runtime compatibility (B4)

4. Every server template sets `SystemCallErrorNumber=EPERM`. A filtered system call then returns an error instead of killing the process. Runtimes generally handle the error, and the failure appears in the server's own logs rather than as a SIGSYS.
5. The Ring 2 default for `TasksMax=` is 64. The manifest may request more within the ring floor, which is checked by kbi-apply against the approval record.
6. Ring 2 templates do not mount a temporary filesystem over `/etc`. `ProtectSystem=strict` makes `/etc` read-only, and the server's unprivileged dynamic user cannot read files that are not world-readable, including KBI's own files under `/etc/kbi`, which are 0600 root (ADR-0010). The dynamic loader cache, CA certificates and resolver configuration therefore remain available to runtimes.
7. Ring 2 templates are tested with real Node and Python stdio servers behind the shim, in CI or a documented manual test. The test covers startup, a tool call, and clean shutdown.

### Name resolution in direct network mode (B5)

8. Direct network mode gains `resolver: system | none`, with `none` as the default. With `system`, kbi-apply adds `IPAddressAllow=127.0.0.53/32` (the systemd-resolved stub) to the unit. Hostnames then resolve through the host's resolver. Without systemd-resolved, servers in direct mode use literal IP addresses.
9. Loopback destinations such as a local database are ordinary direct-mode ranges and need nothing special: the approval record lists `127.0.0.1/32` or `::1/128` with the port.
10. The postgres example (sections 3.8 and 4.1) is rewritten for the common desktop case, a database on `localhost:5432`.

### Example manifest capability (B6)

11. The postgres example drops `CAP_NET_BIND_SERVICE`. A database client does not need it, and without `AmbientCapabilities=` it would have no effect anyway. Examples request only what the server uses.

### kbi-apply socket binding (B8)

12. `kbi-apply.service` declares its sockets explicitly:

    ```ini
    [Service]
    Sockets=kbi-apply-units.socket kbi-apply-admin.socket
    ```

    The service receives both descriptors named by `FileDescriptorName=` (`units` and `admin`) and dispatches by name.

### Kernel privileges (B11)

13. The kernel's polkit grant is removed, together with `/etc/polkit-1/rules.d/50-kbi-kernel.rules` and ADR-0002 decision 2. The kernel never controls units:
    - socket activation starts servers on first connection;
    - idle release relies on servers exiting on end-of-file;
    - status is read without privilege.

    `kbi server start`, `stop` and `restart` invoke `systemctl` as root.

### Egress address checks (B12)

14. Kbi-egress refuses resolved destinations in the following ranges unless the approval record names the destination explicitly. This is so root can, for example, allow a NAS on the LAN.

    | Category | IPv4 | IPv6 |
    |---|---|---|
    | Unspecified, loopback, link-local | `0.0.0.0/8`, `127.0.0.0/8`, `169.254.0.0/16` | `::/128`, `::1/128`, `fe80::/10` |
    | Private, unique local | `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16` | `fc00::/7` |
    | Carrier-grade NAT, benchmarking | `100.64.0.0/10`, `198.18.0.0/15` | none |
    | Multicast, reserved, broadcast | `224.0.0.0/4`, `240.0.0.0/4`, `255.255.255.255/32` | `ff00::/8` |
    | Documentation | `192.0.2.0/24`, `198.51.100.0/24`, `203.0.113.0/24` | `2001:db8::/32` |
    | IETF protocol assignments | `192.0.0.0/24` | none |
    | Translation and mapping | none | `64:ff9b::/96`, `64:ff9b:1::/48`, `::ffff:0:0/96` |

15. IPv4-mapped and IPv4-compatible IPv6 addresses are converted to IPv4 before checking. The unit-level `IPAddressDeny=` list for egress instances matches the same table. The proxy's own check remains the primary control.

### Core-fs label (B13)

16. The core-fs template replaces `Environment=KBI_RING=0` with `Environment=KBI_ROLE=agent-fs`. Code that keys on `KBI_RING` therefore never treats the component that runs agent-chosen commands as Ring 0.

### Tier configuration (B14)

17. The change in the `tiers.yaml` schema is recorded as breaking. `tier1` changes from a list of server names to a list of `{server, tools}` entries, and the kernel's `TierConfig` changes to match. The migration list in the architecture document notes it.
18. `list_namespace_tools` applies the same exec gate as listing and calling: gated tools are not shown to agents without exec. The gate is the compiled-in one from ADR-0010 decision 18.

### Stale descriptions (B15)

19. Comments and descriptions in the tree and in section 2 are corrected:
    - `group_mgmt.rs` says `mcp-server-*`; it should say `kbi-server-*`;
    - `repository.rs` says it fetches from remote registries, which it does not, and it loses installation entirely under ADR-0010;
    - `user_mgmt.rs` is removed under ADR-0009.

### Unit validation in CI (B16)

20. CI runs `systemd-analyze verify` either against an installed tree using `--root=`, or with stub executables at every `ExecStart` path, so that "not executable" warnings reflect real problems. The rule "any warning fails the build" applies under one of these setups. The verify step at apply time (ADR-0008 decision 16) runs against the real installed tree and needs neither.

## Consequences

- Proxied and remote servers can reach their egress proxy.
- Ring 2 servers built on common runtimes can start. Filtered system calls produce errors rather than kills.
- Direct-mode servers can use hostnames on hosts running systemd-resolved, and local services through loopback.
- The kernel has no privilege over systemd at all.
- Every example and shipped template must be updated. This includes the shipped `ring2.service.template` and the polkit rule file, which is removed.
- CI gains a stub-executable or installed-tree setup for unit verification, and a Ring 2 runtime test.

## Alternatives considered

- **Keep the `/etc` tmpfs at Ring 2 and bind in the files runtimes need.** Rejected. The list of files varies by runtime and distribution and would break unpredictably. It also adds no protection beyond `ProtectSystem=strict` and file permissions.
- **Keep the kernel's polkit grant for start, stop and status.** Rejected. The kernel needs none of these, and least privilege for the kernel costs nothing.
- **Resolve hostnames at render time and allow the resulting addresses.** Rejected. Addresses change, which is the same reason ADR-0005 rejected address allow-lists for remote servers.
- **Keep `SystemCallFilter` with its default kill action for clarity of failure.** Rejected. A kill gives the server no chance to log or recover, and debugging it requires reading audit logs.

## Verification needed

- Confirm that `BindReadOnlyPaths=` can target a path inside the unit's own `RuntimeDirectory=` on the target systemd version. This depends on systemd creating the runtime directory before setting up the namespace's bind mounts. Confirm also that a socket bind-mounted this way accepts `connect()` from the dynamic user.
- Confirm that `IPAddressAllow=127.0.0.53/32` together with `IPAddressDeny=any` permits resolution through the resolved stub, over both UDP and TCP.
- Run Node and Python stdio servers at Ring 2 with the new defaults, and record any further system calls they need. Those calls may need to move into the default Ring 2 filter or into a documented `syscalls` request.
- Confirm the `Sockets=` and `FileDescriptorName=` behaviour for a service bound to two socket units on the target version.
