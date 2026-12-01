# ADR-0043: Root's decisions for Phase 4a section 5 (packages), before coding

Date: 2026-12-01
Status: Proposed
Amended by: ADR-0044 (d7 and d8)
Amends: ADR-0010 d7 to d10 (the archive format, the handover, the strict reader and quarantine expiry made specific; quarantine entries named by the digest's hex part); ADR-0021 d1 (quarantine entries named by hex); ADR-0030 d2, d7 and d8 (a file descriptor on the admin socket, the archive read timeout, and `result` in audit records); ADR-0040 d1 (Phase 4a's root-only checks run with Phase 4b's); architecture.md Revision 3 sections 3.4, 6.2, 10.4, 15 and the ownership table
Source: the scope check for Phase 4a section 5 (docs/plans/phase-4-plan.md, section 5), and root's answers on 2026-11-30 and 2026-12-01; recorded before coding at root's rule that every decision gets an ADR (docs/plans/README.md, items 2 and 5)

## Context

Section 5 builds the package handling that ADR-0010 d7 to d11 and ADR-0021 d1 to d3 decided: an uncompressed POSIX tar archive handed to kbi-apply as a file descriptor, read by KBI's own strict reader (ADR-0040 d2), unpacked into quarantine, and installed by digest.

The scope check tested the rules against archives made by common tools, on this development host with GNU tar 1.35, Python's `tarfile` and `git archive`:

- **Plain `tar -cf` writes GNU format.** GNU tar's default is `--format=gnu`, whose header magic (`ustar  \0`) is not POSIX. A strict ustar and pax reader rejects every archive made without a format option.
- **`tar --format=pax` writes `atime`, `ctime` and `mtime` in an extended header for every entry.** Python's `tarfile` writes `mtime` for every entry. A reader that accepted only `path`, `linkpath` and `size` would reject both.
- **`git archive` starts every archive with a pax global header** holding one key, `comment`, the commit ID.
- **`tar -C dir -cf x.tar .` names entries `./`, `./a.txt` and so on.** ADR-0010 d9 rejects `..` components and says nothing of `.`.

It also found five gaps in the code and the earlier decisions:

- kbi-apply handles one request at a time under a single lock (ADR-0030 d6). Reading an archive while holding it blocks policy's requests, and a stalled sender would hold it indefinitely.
- The framing reads with `read_exact`. On Linux, a file descriptor attached to bytes read that way is discarded, so the admin socket must be read with `recvmsg`.
- Audit records hold the request, outcome and reasons, but not the reply's result. A staged archive's digest exists only in the result, so it would not be audited.
- `rerender` replays every stored record through the renderer. A package install stored as a record would be replayed and reported as a failure.
- `apply.toml` documents `[packages] quarantine_expiry_hours = 24` (architecture.md 6.2), but kbi-apply does not read `apply.toml` yet; platform install writes it in Phase 4b section 9.

Root agreed to every proposal from the scope check. Each decision below is root's.

## Decision

### The archive format

1. **POSIX ustar and pax only.** A header must carry the POSIX magic `ustar\0` and version `00`. GNU-format and pre-POSIX (V7) headers reject the archive, and the error names the fix: rebuild with `tar --format=pax`. This makes ADR-0010 d7 specific; it does not widen it.
2. **Pax extended headers** (type `x`) apply to the next entry:
   - `path`, `linkpath` and `size` are used;
   - `mtime`, `atime`, `ctime`, `uid`, `gid`, `uname` and `gname` are accepted and ignored, because timestamps are not kept and ownership is normalized to root;
   - any other key, including extended attributes and sparse-file keys, rejects the archive.
3. **Pax global headers** (type `g`) are accepted only when their sole key is `comment`, which is ignored. Any other global header rejects the archive.
4. **`.` path components are dropped**, so `./a.txt` is `a.txt`, and the entry `./` names the package root and is skipped. `..` components, absolute paths and non-UTF-8 paths are still rejected (ADR-0010 d9).
5. **Entry types:** regular files (`0` and NUL), directories (`5`) and symbolic links (`2`), within ADR-0010 d9's rules. Every other type rejects the archive. The error for a hardlink names `--hard-dereference`.
6. **Timestamps are ignored.** Missing parent directories are created, mode 0755. A directory entry for a directory that already exists is accepted. Any other repeated path rejects the archive.
7. **After the end-of-archive marker,** only zero bytes may follow, up to the end of the stream. The stream as read has its own size limit, so padding cannot keep a read going.

### The handover

8. **The file descriptor travels with the `stage-package` frame**, as SCM_RIGHTS ancillary data on its bytes (ADR-0010 d8).
   - The admin socket reads every frame with `recvmsg`, so a descriptor is never silently discarded.
   - A descriptor on any other frame is closed and that request rejected. A `stage-package` request without exactly one descriptor is rejected.
   - The descriptor must be a regular file or a pipe, open for reading.
9. **One request at a time stays** (ADR-0030 d6): staging holds the lock, since install flows are serial. Reading the archive has a 30-second inactivity timeout, like the connection's, so a stalled sender cannot hold the lock indefinitely.

### Quarantine

10. **Quarantine entries are named by the digest's hex part**, `/var/lib/kbi/quarantine/<hex>/`, like installed packages (ADR-0029 d2).
    - An archive is unpacked into a private staging directory, `/var/lib/kbi/quarantine/.staging-*` (0700), and renamed to its entry (0755) only after it is unpacked completely.
    - The registry therefore never sees a partly unpacked package.
11. **Expiry is swept at the start of every `stage-package` request.** From Phase 4b, `kbi-apply-boot.service` sweeps too.
    - An entry's age is its directory's modification time. Staging a digest that is already in quarantine returns the existing entry and resets its age.
    - Leftover staging directories are always removed; with one request at a time, none can be in use during a sweep.
    - The expiry is fixed at 24 hours until Phase 4b section 9, when kbi-apply reads `quarantine_expiry_hours` from `apply.toml`.

### Installing and removing

12. **Install** checks that the approval record for the server names the digest, then renames `quarantine/<hex>/` to `packages/<server>/<hex>/` (ADR-0010 d10).
    - Installing a digest that is already installed is accepted, and any quarantine copy is removed.
    - A digest that is not in quarantine is rejected, and the error says to stage the archive again.
13. **No stored record for packages.** The packages directory is its own record, because kbi-apply is its only writer (ADR-0010 d1).
    - A removal function deletes only `packages/<valid server name>/<64 lowercase hex>/`. It never follows symbolic links and does not cross mount points.
    - Section 5 builds and tests it. The `uninstall-server` request and the removal of the old digest after an update arrive with their flows, in Phase 4b and Phase 7.

### Audit and testing

14. **Audit records carry `result`** whenever the reply has one, so a staged archive's digest is recorded (amends ADR-0030 d8).
15. **Phase 4a's root-only checks run in `scripts/live/phase4.py`** with Phase 4b's, in section 10, together with the clean-build VM test root asked for at the end of Phase 4 (amends ADR-0040 d1, which gave each half its own live checks). Hostile archives are built in the test code, not kept as binary files.

## Consequences

- Archives from `tar --format=pax`, `tar --format=ustar`, Python's `tarfile` and `git archive` are accepted. An archive from plain `tar -cf` on a GNU system is rejected with an error naming `--format=pax`.
- The reader still accepts no hardlinks, devices, FIFOs, sparse files or extended attributes.
- The admin socket's reader changes for every request type, and the protocol crate gains a client that sends a descriptor.
- The audit log gains a field. Existing records are unchanged.
- An installed package has no entry in `/var/lib/kbi/apply/records/`, and `rerender` does not touch packages.

## Alternatives considered

- **Accept only `path`, `linkpath` and `size` in pax headers.** Rejected by the tests above: GNU tar's and Python's pax output would fail.
- **Accept GNU format.** Rejected by root: it enlarges root-run parsing of untrusted input, and the fix for authors is one flag.
- **Unpack outside the lock and take it only for the final rename.** Not chosen. Install flows are serial, and the timeout bounds a stalled sender.
- **A timer unit for expiry.** Not chosen: a sweep on every stage request needs no new unit.
- **Store package installs as output records.** Rejected: `rerender` would replay them through the renderer.
