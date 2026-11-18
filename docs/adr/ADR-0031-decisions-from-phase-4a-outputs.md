# ADR-0031: Decisions made while implementing Phase 4a section 2 (writing outputs)

Date: 2026-11-17
Status: Proposed
Amends: ADR-0008 d12 (records are kept per request subject), d13 (`daemon-reload` only when a file changed), d14 (files kbi-apply never recorded are saved aside before being replaced, and an edited file is saved rather than deleted on removal)
Source: docs/plans/phase-4-plan.md, section 2 decisions log (committed as `da46323`), checked against the code; recorded as an ADR at root's instruction that every decision gets one

## Context

Section 2 built kbi-apply's outputs: atomic writes, records with hashes, saved edits, removal and `rerender` (ADR-0008 d12 to d15, d18; architecture.md 3.4 steps 6 to 8). Its decisions were recorded only in the plan's decisions log. This ADR lists them as decisions.

## Decision

1. **No unrecorded changes** (root). The audit log is opened for appending before a request is handled. If that fails, the request is refused, and its record goes to the journal (ADR-0030 d9).
2. **Records.**
   - There is one record per request subject: `<state>/records/<kind>/<name>.json`, holding the accepted request and the `sha256` of each file written for it.
   - The kind is the request type, and the name a server name or a username. A record is therefore kept per request type and server, for example `unit/postgres` and `profile/postgres`, not one per server as ADR-0008 d12 put it.
   - The kind must be lowercase letters and hyphens, and the name must follow the server-name or username grammar, so a record path cannot leave the records directory.
   - Records are 0600 in 0700 directories.
3. **Output roots.**
   - Generated files are written only under `/etc/systemd/system`, `/etc/kbi/generated` and `/etc/kbi/sampling`.
   - Every target must be absolute, normalized and strictly inside a root. All of a request's targets are checked before any is written.
   - A recorded path is checked again before it is removed, so a corrupt record cannot reach outside.
   - Packages and quarantine are handled separately (section 5).
4. **Files kbi-apply did not write.**
   - A file kbi-apply has no record of, found where it must write, is saved aside like a root edit before being replaced. ADR-0008 d14 covered only files whose recorded hash differs.
   - A symlink at a target is replaced, not followed. The symlink itself is what is saved.
5. **Saved names:** `<file>.kbi-saved-<YYYYMMDDTHHMMSSZ>`, in UTC, with `-2`, `-3` and so on added if that name is taken.
6. **Removal.**
   - A file dropped from a request's output set, or recorded for a removed subject, is deleted if it still matches its hash.
   - A file root edited is saved aside instead of deleted, so an edit is never lost.
   - A missing file is skipped. Empty directories are left in place.
7. **Unchanged files are not rewritten.** A file is unchanged when it matches both its record and the new contents. `daemon-reload` runs once per request, and only if a file was written or removed. ADR-0008 d13 had it follow every write.
8. **The atomic write.**
   - A temporary `.<name>.kbi-tmp-<pid>` is created in the destination directory, exclusively and with `O_NOFOLLOW`. A leftover of that name from a crashed run is removed first.
   - The mode is set explicitly, whatever the umask. An optional group is set with `fchown`; the owner stays root.
   - The file is synced, renamed over the target, and the directory synced. The temporary file is removed on failure.
   - Missing parent directories are created with the file's directory mode: 0755 by default, 0700 for records.
9. **Known limitation: partial failure** (accepted by root). A request's files are written one by one, and its record is stored after all of them. If a write fails part-way, the files already written are not in the record. The next apply treats them as foreign and saves them aside: nothing is lost, but they appear as saved files. Storing the record as each file is written would avoid this, and can be done if it proves to matter.
10. **`rerender`** re-applies every stored request, in record order (kind, then name).
    - The reply is accepted, and its result lists the records re-rendered with whether each changed, those that failed with their reasons, and notes on saved files.
    - A record that fails keeps its files.
    - Since section 4, each stored request is checked again in full first (ADR-0029 d11).
11. **Test seams.** systemd and the renderers are passed in (`serve_with`), so the tests count `daemon-reload` calls instead of making them, and can use a test renderer. The installed binary uses the real ones. Since section 4 the verifier is passed in the same way (ADR-0029 d9).

## Consequences

- Every generated file has a recorded hash. A change made outside kbi-apply is always saved before kbi-apply writes over or removes the file.
- A host change is never made without a record in the audit log.
- systemd is reloaded only when something changed, so a repeated request is cheap and leaves no trace beyond its audit record.
- One server can have several records, one per request type.

## Alternatives considered

- **Refuse to overwrite a file kbi-apply did not record.** Rejected, as for root's edits in ADR-0008: it would block regeneration. Saving it follows the same convention.
- **One record per server holding every request type.** Not chosen. Separate records let a unit request and a profile request be applied, re-rendered and fail independently.
- **Store the record before writing.** Not chosen for now; see decision 9.
