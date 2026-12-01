# ADR-0044: Decisions made while implementing Phase 4a section 5 (packages)

Date: 2026-12-01
Status: Proposed
Amends: ADR-0010 d9 (link targets may climb only at their start; control characters refused in paths and targets; the limits apply to normalized paths); ADR-0030 d2 (the units socket is also read with `recvmsg`, and too many descriptors close the connection); ADR-0043 d7 and d8 (the end-of-archive marker and the stream limit made specific; descriptors refused on both sockets); architecture.md Revision 3 sections 2 and 10.4
Source: the implementation of Phase 4a section 5 (docs/plans/phase-4-plan.md, section 5), after root's decisions in ADR-0043; at root's rule that every decision gets an ADR (docs/plans/README.md, item 5)

## Context

Section 5 built package staging, expiry, install and removal in `apply/src/package/`, the descriptor-passing framing in `crates/kbi-apply-protocol`, and `result` in audit records, following ADR-0010 d7 to d11, ADR-0021 d1 to d3 and root's decisions in ADR-0043. Building them needed the decisions below, which neither those records nor the plan specified.

The first one matters most. ADR-0010 d9 accepts a relative symbolic link "whose target, resolved lexically from the link's directory, stays inside the package tree". Checking each link on its own does not keep links inside the package at run time, because a lexical check treats every component as a directory, while at run time a component can be another link:

- `sub/up -> ..` resolves lexically to the package root: allowed.
- `s -> sub/up/..` resolves lexically to `sub`: allowed.
- At run time `sub/up` is the package root, so `s` is the root's parent, outside the package.

## Decision

### The reader

1. **A link target may climb only at its start.** Its `..` components must all come before its first name, as in `../../lib/x`. A `..` after a name, as in `sub/up/..`, rejects the archive.
   - The link's own parent directories are real directories that kbi-apply created, since every component is opened without following links. Each `..` therefore climbs through real directories, and the lexical check of the climb is exact.
   - After the climb, the target only descends. Descending through another link restarts the same argument from that link's own real directory, so no combination of links can leave the package.
   - This narrows ADR-0010 d9. Targets such as `../lib/x` and `data/file` are unaffected.
2. **Control characters are refused** in paths and link targets, as in every string kbi-apply accepts (ADR-0030 d3).
3. **The limits apply to the normalized path.** The 255-byte and depth-32 limits are measured after `.` and empty components are dropped. A link target is limited to 255 bytes.
4. **The stream limit is 2 GiB:** 1 GiB of content, plus a header, a pax header and padding for each of up to 100,000 entries.
5. **Pax headers** (`x` and `g`) are at most 8 KiB. The archive is rejected by:
   - a pax record whose length does not match;
   - an empty value;
   - a key repeated within one header;
   - a `size` that is not decimal digits;
   - an empty global header;
   - a pax header followed by another pax header, or by the end-of-archive marker.
6. **Headers.**
   - The checksum is verified as the unsigned sum.
   - Numeric fields are strict octal: optional leading spaces, then digits, then only NULs or spaces. GNU's base-256 form is rejected with the `--format=pax` hint.
   - The `mtime`, `uid`, `gid`, `uname`, `gname` and device fields are not read.
7. **The end-of-archive marker is two zero blocks** and is required.
   - A zero block followed by a header rejects the archive.
   - So does a stream that ends without the marker, or with only one zero block.
   - After the marker, only zero bytes may follow (ADR-0043 d7).
8. **Entry types and sizes.**
   - A regular file is type `0` or NUL. Type `7` (contiguous) is rejected with the other types.
   - A file or link whose path ends in `/`, or names the package root, is rejected.
   - A directory or link with a non-zero size is rejected.
9. **Counting.**
   - The entry limit counts files, directories and links named in the archive. It does not count pax headers, implicit parent directories, or the root entry `./`, which is accepted only as a directory.
   - The size limit counts regular files' sizes, and is checked from the header before any content is read.
10. **Ownership** is that of the process unpacking, root when installed. The archive's owner fields are ignored.

### Staging, install and removal

11. **Durability.** Files are not synced one by one. Instead:
    - one `syncfs` of the staging directory's filesystem runs before the rename into quarantine;
    - the quarantine directory is synced after the rename;
    - install syncs both directories after its rename.
12. **No replacement.** Both renames use `renameat2` with `RENAME_NOREPLACE`, so neither can replace an existing quarantine entry or installed package.
13. **Staging directories** are named `.staging-<pid>-<nanoseconds>`.
14. **Modes.**
    - `quarantine` and `packages` are created if missing and set to 0755 each time they are used, whatever the umask.
    - `packages/<server>` is created at 0755.
    - Every directory and file kbi-apply creates gets its mode explicitly.
15. **The archive descriptor check also refuses `O_PATH` descriptors.** They report `O_RDONLY` but cannot be read.
16. **Replies.**
    - `stage-package` returns `digest`, `entries`, `bytes`, `existing`, `swept` and `notes`.
    - A quarantine entry the sweep cannot remove becomes a note. It does not refuse the stage.
    - `install-package` returns `installed`, the package path, and `existing`.
17. **The sweep** removes only names kbi-apply writes: `.staging-*` and 64-hex directories. Anything else in quarantine is left alone. Age is measured in whole seconds, and a modification time in the future counts as age 0.
18. **Install.**
    - A digest already installed is accepted even with no quarantine copy.
    - The request carries no version, so the approval's version is not compared.
    - A rename that fails because quarantine and packages are on different filesystems gets its own error, naming ADR-0010 d10.
19. **Removal.**
    - It descends at most 64 directories.
    - It detects a mount point by device number and by `statx` mount ID, so a bind mount from the same filesystem is caught.
    - An emptied `packages/<server>` directory is left in place, as empty directories are for outputs (ADR-0031 d6).
    - A package that is not there is reported as not removed, not as an error.

### The protocol

20. **Descriptors.**
    - The reader takes exactly one frame's bytes per frame, so a descriptor is always attributed to the frame it came with.
    - At most four descriptors are received with one frame. More are a protocol error: the request is rejected and the connection closed, like an oversized message.
    - Received descriptors are close-on-exec.
21. **Both sockets are read with `recvmsg`.** A descriptor sent on `units` is therefore refused with a reason, not silently dropped. A message whose envelope is refused has its descriptors closed.
22. **The client** `call_with_fd` sends the descriptor with the frame's first `sendmsg`, then writes the rest. `libc` becomes a dependency of the protocol crate.
23. **Staging runs on a blocking thread** while the one-request lock is held, so the runtime stays responsive. The archive's inactivity timeout is the connection's read timeout, `ApplyConfig.read_timeout`. The expiry and limits are in `ApplyConfig.packages`.

### Code and tests

24. **Layout.** The code is `apply/src/package/`:
    - `mod.rs`: staging, sweep, install and removal;
    - `tar.rs`: the reader and the unpacker;
    - `fsops.rs`: operations relative to directory descriptors.

    The request types are `StageRequest` and `InstallRequest` there. `spec/apply-request-schema.json` now describes the admin package requests too, and its examples are parsed through those types.
25. **Tests.** `apply/tests/package.rs` covers:
    - archives from `tar --format=pax`, `tar --format=ustar`, `tar -C dir .`, Python's `tarfile` and `git archive`, each skipped with a message if the tool is not installed;
    - GNU format;
    - 38 hostile archives built in the test code;
    - the limits, modes and digest;
    - restaging and the sweep, pipes and a stalled pipe, descriptor kinds;
    - install and removal.

    Elsewhere:
    - `apply/tests/package_umask.rs` runs alone, because the umask is process-wide.
    - `apply/tests/protocol.rs` stages and installs over the admin socket, and checks the audited digest and the refused descriptors.
    - The protocol crate tests that descriptors arrive with their own frame, the descriptor limit, and the client.

## Consequences

- An archive with a link such as `a/../b` is rejected. Writers do not normally produce such targets.
- Every rule of ADR-0010 d9 and ADR-0043 d1 to d7 has a test, as do the decisions above.
- What needs root is left to the Phase 4 live run (ADR-0043 d15):
  - root ownership of unpacked files;
  - the system calls under `kbi-apply.service`'s `SystemCallFilter=@system-service`, namely `renameat2`, `syncfs` and `statx`;
  - the same-filesystem check.

## Alternatives considered

- **Check each link's target at run time against the unpacked tree.** Rejected: it depends on the order of entries, and a later link can change what an earlier target resolves to.
- **Reject every `..` in link targets.** Rejected: `../lib/x` is common and safe under decision 1.
- **`fsync` every file.** Rejected: up to 100,000 calls, where one `syncfs` gives the same guarantee before the rename.
- **Receive descriptors only on the admin socket.** Rejected: one sent to `units` would be dropped without a reason.
