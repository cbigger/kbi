# ADR-0028: Path grants beneath hidden directories, and capabilities at Ring 0

Date: 2026-11-17
Status: Proposed
Amends: ADR-0008 d1 (capabilities are refused at Ring 2, not limited to Ring 1), ADR-0020 d6 (the form of `ProtectHome=` for a shared server with a path grant beneath it); architecture.md Revision 3 sections 3.4, 3.9, 4.1 and Appendix A
Source: the scope check for Phase 4a section 4 (rendering), with tests against systemd 257 on Debian 13

## Context

**Path grants.** A unit request may carry `paths.read_only` and `paths.read_write`, each bounded by the approval record (ADR-0008 d1). The renderer has to make each granted path visible inside the server's sandbox, and writable for `read_write`. Every server sandbox hides parts of the filesystem, in one of two ways:

- **Inaccessible.** The directory is replaced by an empty node with mode 000, which nothing can enter. `ProtectHome=yes`, the floor for shared servers (ADR-0020 d6), does this to `/home`, `/root` and `/run/user`. The Ring 2 template also lists `InaccessiblePaths=/root /boot /srv` (architecture.md 3.9).
- **Empty tmpfs.** An empty, read-only temporary filesystem is mounted over the directory. Ring 2 does this to `/var` with `TemporaryFileSystem=/var:ro`. Per-agent servers do it to `/home`, `/root` and `/run/user` with `ProtectHome=tmpfs`.

systemd offers two kinds of directive for a granted path:

- `ReadOnlyPaths=` and `ReadWritePaths=` change the access mode of a path as the sandbox already sees it;
- `BindReadOnlyPaths=` and `BindPaths=` mount the host's path into the sandbox.

Both were tested against a granted directory beneath a hidden one, in the systemd 257 user manager on Debian 13:

| Parent hidden by | `ReadOnlyPaths=` | `BindReadOnlyPaths=` |
|---|---|---|
| empty tmpfs | the unit fails to start (`226/NAMESPACE`) | works |
| inaccessible | the unit starts; the granted path is unreachable (permission denied) | the unit starts; the granted path is unreachable (permission denied) |

Two things follow:

- Binds are the only form that works beneath a tmpfs. Core-fs already renders its path grants as binds for this reason (register section 26, item 4).
- Beneath an inaccessible directory, no directive makes a grant reachable, and the failure is silent: root approved the path, the server starts, and it cannot see the path. Examples are a shared server granted `/home/alice/projects`, and a Ring 2 server granted anything under `/srv`.

**Capabilities at Ring 0.** ADR-0008 d1 limits `capabilities` to "Ring 1 only". Read literally, a Ring 0 package, the most trusted ring, gets no capabilities, while a Ring 1 package may. Every other floor orders the rings, with Ring 0 never sandboxed more tightly than Ring 1. Elsewhere the documents use the same phrasing for "Ring 1 and above", as in "direct mode is Ring 1 and above". The closed set is `CAP_NET_BIND_SERVICE` alone, so the practical stakes are small, but kbi-apply needs one reading.

## Decision

### Path grants

1. A server unit renders path grants as binds of each path onto itself: `BindPaths=` for `read_write` and `BindReadOnlyPaths=` for `read_only`. It never uses `ReadWritePaths=` or `ReadOnlyPaths=` for grants. This applies to shared and per-agent server units at every ring, as it already does to core-fs.
2. When a granted path lies at or beneath a directory that the template would make inaccessible, that directory is hidden with an empty read-only tmpfs instead, and the bind makes the granted path visible:
   - a shared server with a grant at or beneath `/home`, `/root` or `/run/user` gets `ProtectHome=tmpfs` instead of `ProtectHome=yes`;
   - at Ring 2, a directory in the template's inaccessible list (`/root`, `/boot`, `/srv`) with a grant at or beneath it is mounted with `TemporaryFileSystem=<directory>:ro` instead of being listed in `InaccessiblePaths=`.

   Without such a grant, the templates keep `ProtectHome=yes` and the inaccessible list unchanged. The hiding is the same in effect: the directory appears empty and read-only, apart from the granted paths. Per-agent servers already use `ProtectHome=tmpfs` (ADR-0020 d6).

### Capabilities

3. ADR-0008 d1's "Ring 1 only" for `capabilities` means "never at Ring 2". A Ring 0 or Ring 1 request may name capabilities from the closed, compiled-in set, within the approval record. Ring 2 keeps an empty capability set. The rings stay ordered: Ring 0 is never sandboxed more tightly than Ring 1.

## Consequences

- A grant beneath a directory the templates hide is visible to the server as approved, instead of silently unreachable.
- A shared server's unit shows `ProtectHome=tmpfs` only when it has a grant under a home directory, so the common case stays as reviewed.
- Ring 0 packages may receive `CAP_NET_BIND_SERVICE` when root approves it.
- The checks in kbi-apply change: capabilities are refused at Ring 2 rather than at every ring but 1.

## Alternatives considered

- **Refuse grants beneath a hidden directory.** Rejected. A root-approved grant would be impossible to use, and root would have to re-approve a different path.
- **`ProtectHome=tmpfs` for every shared server.** Not chosen. It hides home directories just as well, but changes every shared unit when only a few need it.
- **`ReadWritePaths=` and `ReadOnlyPaths=` for grants.** Rejected by the tests above: they fail beneath a tmpfs and cannot reach beneath an inaccessible directory.
- **Keep the literal reading of "Ring 1 only".** Rejected. Ring 0 would be stricter than Ring 1 in one respect only, with no reason recorded.

## Verification needed

- The mechanisms were tested on scratch directories in the user manager, with `PrivateUsers=yes`. Confirm the specific cases in the system manager: a shared server with `ProtectHome=tmpfs` and a bind beneath `/home`; a Ring 2 server with `TemporaryFileSystem=/srv:ro` and a bind beneath `/srv`; and a Ring 2 bind beneath `/var`. The Phase 4 live run in a disposable VM covers this.
