# ADR-0030: Decisions made while implementing Phase 4a section 1 (the kbi-apply crate and its protocol)

Date: 2026-11-17
Status: Proposed
Amended by: ADR-0043 (d2, d7 and d8); ADR-0044 (d2)
Amends: ADR-0008 d2 (the message limit is fixed at 64 KiB, with the framing and its failure handling)
Source: docs/plans/phase-4-plan.md, section 1 decisions log (committed as `c51937d`), checked against the code; recorded as an ADR at root's instruction that every decision gets one

## Context

Section 1 built kbi-apply's request loop and the protocol between kbi-apply and its callers (ADR-0008 d2, d10, d11; ADR-0009 d4; architecture.md 3.4). Its decisions were recorded only in the plan's decisions log. This ADR lists them as decisions. Where a later section changed one, the later record is named.

## Decision

1. **A shared protocol crate.** `crates/kbi-apply-protocol` holds framing, request types, envelope checks, replies and the client (`call`), for kbi-apply and the CLI. The CLI uses it from Phase 4b.
2. **Framing.**
   - Each message is a 4-byte big-endian length followed by that many bytes of JSON, at most 64 KiB in either direction. ADR-0008 d2's proposed limit is adopted.
   - An empty or oversized message is answered with a rejection, and the connection is then closed, because the stream cannot be resynchronised. The body of an oversized message is not read.
   - A truncated message closes the connection.
3. **The envelope.**
   - A request is a JSON object with a string `type`.
   - Every string and every key is refused if it contains a Unicode control character (C0, DEL and C1). This is checked before the type is looked at.
   - Each request type's own fields are parsed strictly by that type's handler (ADR-0032).
4. **Request types and sockets.**
   - The `units` socket takes `unit`, `per-agent-unit` and `profile`.
   - The `admin` socket takes `stage-package`, `install-package`, `apply-agent`, `remove-agent`, `uninstall-server` and `rerender`.
   - A type sent to the wrong socket is rejected and audited.
5. **Peer rules.**
   - `admin` admits uid 0 only. `units` admits uid 0, or a member of `kbi-apply-units` by primary or supplementary group.
   - Groups are read with `SO_PEERGROUPS`: the connected process's actual groups. Policy has the group through `SupplementaryGroups=` in its unit, which an NSS lookup would not show. The constant (59, Linux's generic socket ABI) is defined locally.
   - If `kbi-apply-units` does not exist, `units` admits only root.
   - A refused peer gets one rejection naming its UID. It is audited with no request.
6. **One request at a time,** across all connections, so host changes never interleave. Several requests may share a connection, and are answered in order.
7. **Timeouts.** A connection that sends nothing for 30 seconds is closed. kbi-apply exits after 60 seconds with no connections, and systemd starts it again on the next one.
8. **The audit log**, `/var/lib/kbi/audit/apply.log`:
   - one JSON line per request, with `time` (RFC 3339, UTC, to the second), `channel` (the socket), `peer` (`uid` and `pid`), `request`, `accepted` and `reasons`;
   - a message that cannot be parsed is quoted, lossily and up to 1 KiB, as `{"unparsed": …}`;
   - the file is 0600 in a 0700 directory, opened for appending only and with `O_NOFOLLOW`;
   - a record that cannot be written is logged to the journal at error level, in full.
9. **No unrecorded changes** (root, 2026-11-11). Before a request is handled, the audit log must be open for appending. While it cannot be, every request is refused: "kbi-apply's audit log cannot be written (…); no request is carried out until it can". Built in section 2.
10. **Placeholders.** Until a later section implements a request type, it is rejected with "<type> requests are not available in this build yet". `--apply-records`, for `kbi-apply-boot.service`, is refused as an unsupported argument until Phase 4b. Section 2 implemented `rerender`, and section 4 `unit`, `per-agent-unit` and `profile` (ADR-0029 d11).
11. **Paths and the root UID are parameters, for tests only.** The installed configuration holds the fixed paths, uid 0 as root, and `kbi-apply-units` from NSS. The test suite passes temporary paths and its own UID and GID (Phase 4 plan, design decision 8; ADR-0026 d4). Since section 4 the paths are one `Layout` (ADR-0029).

## Consequences

- The CLI and kbi-apply share one definition of the protocol.
- A message larger than 64 KiB cannot reach kbi-apply. Package archives therefore travel as file descriptors (ADR-0010 d8), never in a message.
- Peer checks follow the actual process credentials, so policy's unit-granted group works without an NSS entry for the membership.
- kbi-apply refuses to work rather than act without an audit record.

## Alternatives considered

- **Resynchronising after an oversized message.** Rejected. The length prefix is the only framing, so the stream position cannot be trusted after one.
- **Reading groups through NSS.** Rejected. NSS does not show groups granted by `SupplementaryGroups=`.
- **Handling requests concurrently.** Rejected. Host changes, such as two writes to the same unit, must not interleave.
