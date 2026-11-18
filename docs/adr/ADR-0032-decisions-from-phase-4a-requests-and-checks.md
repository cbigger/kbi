# ADR-0032: Decisions made while implementing Phase 4a section 3 (typed requests and checks)

Date: 2026-11-17
Status: Proposed
Amends: ADR-0008 d1 (the request shapes, bounds and reserved environment keys are fixed), d4 (ring, transport and package must equal the approval's)
Source: docs/plans/phase-4-plan.md, section 3 decisions log (committed as `df7caa0`), checked against the code; recorded as an ADR at root's instruction that every decision gets one

## Context

Section 3 built the typed requests on the `units` socket and their checks against the grammar, the compiled-in ring floor, the approval record and the host (ADR-0008 d1 to d5; ADR-0020). Its decisions were recorded only in the plan's decisions log. This ADR lists them as decisions. Two were open questions, which root answered in section 4; the answers are recorded in ADR-0028 and ADR-0029, and named below.

## Decision

### Shapes

1. **Three request types.**
   - `unit` and `per-agent-unit` share one shape. `home_access` is required for `per-agent-unit` and refused for `unit`.
   - `profile` is the profile document of architecture.md section 5, plus `type`.
   - `spec/apply-request-schema.json` describes all three. A test parses each of its examples through the strict Rust types, and checks that every property the schema names appears in an example, so the schema cannot drift from the code unnoticed.
2. **Bounds.**
   - lists: at most 64 items. Strings: at most 4,096 bytes. Credentials: at most 32. Entry paths: at most 255 bytes;
   - memory: 16 MiB to 1 TiB, in bytes. Tasks: 1 to 65,536. CPU: 1 to 10,000 percent of one CPU. Sessions: 1 to 64;
   - versions match `[A-Za-z0-9._+~-]{1,64}`. Digests are `sha256:` and 64 lowercase hex digits;
   - credential names match `[a-z0-9_-]{1,64}`. Environment keys match `[A-Z_][A-Z0-9_]*`, at most 128 characters. Tool names are 1 to 128 characters of `[A-Za-z0-9_.-]`.
3. **Reserved environment keys,** which a request may never set:
   - `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `NOTIFY_SOCKET`, `CREDENTIALS_DIRECTORY`, `INVOCATION_ID`, `JOURNAL_STREAM` and `MAINPID`;
   - systemd's `RUNTIME_DIRECTORY`, `STATE_DIRECTORY`, `CACHE_DIRECTORY`, `LOGS_DIRECTORY` and `CONFIGURATION_DIRECTORY`;
   - every key starting `LD_`, `LISTEN_`, `SYSTEMD_`, `WATCHDOG_` or `KBI_`.
4. **Closed sets.**
   - Additional syscall groups: an empty set, so no request can name one. This was an open question; root decided to keep it empty (ADR-0029 d5).
   - Capabilities: `CAP_NET_BIND_SERVICE` only.
5. **Paths and entries are checked as text, segment by segment.** A path must be absolute, with no empty, `.` or `..` segment and no trailing slash. An entry must be relative, with the same segment rules. Since section 4, an entry also holds no `\`, `"` or `'` (ADR-0029 d3). The tests found that `Path::components` silently drops a `.` in the middle of a path, so `/srv/./x` had passed; text segments are checked instead.

### The ring floor

6. **Ring 2** allows no network, the `socket` and `stdio` transports only, no additional syscall groups, and home access read-only at most. The floor holds whatever the approval says.
7. **Capabilities** were limited to Ring 1, following ADR-0008 d1 literally. This was an open question. Root decided that they are refused at Ring 2 only, so Ring 0 may have them (ADR-0028 d3), and the check now follows that.

### Against the approval record

8. **Equality where the approval names one value.** Ring, transport and package must equal the approval's, not merely stay within them. A request for a lower ring than the approved one is refused too, rather than accepted as stricter. Ring 0 therefore needs an approval that grants it.
9. **Instancing** must match the request type: `shared` for `unit`, `per-agent` for `per-agent-unit`.
10. **Network.**
    - Direct ranges must lie within an approved destination, by CIDR containment. Ports must be approved. `resolver: system` must be approved.
    - Proxied hosts are matched by `host:port` against the approval's `hosts` and `auth_hosts`.
    - A host approved as a private destination must carry a range, within its approved range (ADR-0021 d9). A host approved as public must not.
11. **Paths.** A path must equal an approved path or lie inside it; a sibling sharing a prefix (`/srvx` for `/srv`) is not inside. A read-only path may fall under an approved read-write one.
12. **Limits and the rest.** Capabilities, memory, tasks, CPU, the session cap and home access must stay within the approval. Memory (`1G`, `512M`, `64K` or bytes) and CPU (`50%`) are parsed from the approval, and an invalid approval value is reported as such.
13. **Host state,** checked only when everything else passes:
    - no symlink along a request path. Only existing prefixes are checked; a path need not exist yet;
    - the entry must be a regular file in the installed package, with no symlink inside the package along the way. Since section 4 the package directory is named by the digest's hex part (ADR-0029 d2).
14. **Every failure is reported.** A request is rejected with every reason found, and never clamped (ADR-0008 d4).

### Profiles

15. **Profile checks.**
    - The ring must equal the approval's.
    - Sampling and elicitation are enabled only where approved.
    - Each tool's `max_tokens` and `max_rounds` stay within that tool's approval. The profile's limits stay within the largest approved per-tool values.
    - `max_concurrent` is 1 to 16.
    - `tool_use_policy` must be `scope: own_only` and `cross_service: never`, fixed by ADR-0018 d11.
    - `max_message_chars` is 1 to 1,000,000, and a tool's purpose at most 512 characters.
    - Elicitation tools must be approved.

### Approval records

16. **Approval records are parsed strictly.**
    - An unknown field is named in the rejection, so a typo in root's record cannot silently change its meaning.
    - A symlinked record is refused, and records are capped at 256 KiB.
    - The record's `server` must match its file name.
    - The server name is validated before the record's path is formed, so the path cannot leave `/etc/kbi/approvals`.

### Interim behaviour, now replaced

17. **Until section 4,** a `unit` or `profile` request that passed every check was rejected with "the request passes every check; rendering … arrives in Phase 4a section 4", and audited. Section 4 replaced this with rendering (ADR-0029 d11).
18. **Left open by section 3:**
    - `spec/sampling-profile-schema.json` is empty; the profile's shape is described in `apply-request-schema.json` until Phase 11;
    - `units/templates/` was to go in section 4, and now goes in Phase 7 (ADR-0029 d15).

## Consequences

- A request that differs from root's approval in ring, transport or package is refused, even when it asks for less.
- Root's approval record must be exact. A misspelt field is an error, not ignored.
- The schema file and the Rust types are tested against each other.

## Alternatives considered

- **Accept a stricter ring or another transport than approved.** Rejected. kbi-apply would install something root did not review, and policy's view of what is installed would diverge from the approval.
- **Ignore unknown fields in approval records.** Rejected. A typo could silently widen or narrow what root meant.
- **Check paths with `Path::components`.** Rejected; see decision 5.
