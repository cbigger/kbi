# ADR-0013: Wire-name mapping and resource URI rewriting

Date: 2026-11-04
Status: Proposed
Amended by: ADR-0018 (d11); ADR-0022 (d8); ADR-0026 (d6)
Supersedes: ADR-0004 decisions 3 and 4 (tool name restrictions, exclusion, and the fixed length budget) and the URI encoding in decision 5
Amends: ADR-0004 decisions 5 and 6; ADR-0007 decision 21 (relayed sampling content); architecture.md Revision 2 section 6 (routing settings), section 11 (message pipeline) and the naming summary
Source: audit findings C1, C2 and C3 (kbi-audit-2026-10-20.md)

## Context

The kernel merges tools, prompts and resources from many servers into one namespace per agent. ADR-0004 defined how that works, and it leaves three gaps.

**Valid MCP tool names are excluded.** ADR-0004 sends tools on the wire as `<server>__<tool>`. It limits the result to letters, digits, `_` and `-`, at most 64 characters, with server names up to 20 characters and tool names up to 42. A tool outside these rules is excluded, and the only record is an audit-log entry.

MCP 2025-11-25 says tool names should be 1 to 128 characters from `[A-Za-z0-9_.-]`, with dots explicitly allowed (its example is `admin.tools.list`). The stricter rule comes from the LLM APIs behind clients. OpenAI function names, for example, must match `^[a-zA-Z0-9_-]{1,64}$`. The wire rule is therefore needed, but excluding tools silently removes functionality that spec-compliant servers legitimately offer.

**Resource templates break.** ADR-0004 rewrites resource URIs into `kbi://<server>/<percent-encoded original>`. That works for fixed URIs but not for resource templates. Percent-encoding the RFC 6570 template `file:///{path}` produces `file%3A%2F%2F%2F%7Bpath%7D`, which destroys the expression. The client cannot expand it, and an expanded result would not decode back to the URI the server expects.

**URIs inside results are not rewritten.** Servers place resource URIs in more places than `resources/list`:

- `resource_link` content and embedded `resource` content in tool results;
- embedded resources in `prompts/get` results;
- embedded resources in sampling requests the kernel relays (ADR-0007);
- `ref/resource` and `ref/prompt` references in `completion/complete`.

None of these is defined as rewritten. An agent holding a raw server URI from a tool result cannot read it back through the kernel, because the kernel cannot tell which server it belongs to. Several servers may expose the same URI, `file://` URIs being the common case, so the kernel cannot infer the owner.

## Decision

### Tool and prompt names

1. Wire names do not need to be decodable, because the kernel's routing table maps each wire name to its server and original name. They must be deterministic and stable, so agents' prompts, skills and caches keep working across restarts and reconnects.
2. A tool or prompt whose name is in `[A-Za-z0-9_-]+` and whose wire name `<server>__<name>` fits the wire-name budget is passed through unchanged. Most tools take this path.
3. Any other name is mapped:
   1. Every character outside `[A-Za-z0-9_-]` is replaced with `_`. This covers non-ASCII characters, each replaced as a single code point.
   2. A suffix `_<h>` is appended, where `<h>` is the first 6 hexadecimal characters of the SHA-256 of the original name's UTF-8 bytes.
   3. If the result does not fit the budget, the readable part is truncated so that `<server>__<readable>_<h>` fits.

   An empty name maps to the hash alone. For example, `admin.tools.list` on server `myserver` becomes `myserver__admin_tools_list_<h>`.
4. The mapping depends only on the server name and the original name, never on the other tools a server lists. Adding or removing tools cannot change the wire name of an existing tool.
5. If a mapped name collides with another wire name on the same server, the collision is reported in the audit log and by `kbi doctor`. This would require a passed-through name to coincide with a mapped one, or two mapped names to share a hash prefix. The tool that took the mapped path is then given a 12-character hash suffix instead of 6, and that tool's routing-table entry records the longer form. No tool is excluded.
6. The original name is exposed to agents:
   - in the tool's or prompt's `_meta` as `dev.kbi/originalName`;
   - in `list_namespace_tools` output.

   An agent following a SKILL.md that refers to `admin.tools.list` can therefore find the wire name.
7. At install, the CLI's review step (ADR-0010 decision 14) shows every name that will be mapped, alongside its wire name, for information.
8. The wire-name budget is configured in kernel.toml as `max_wire_name`, default 64, so root can raise it for clients that accept longer names. The kernel refuses a value below 32, so that every server name leaves room for a readable part and the hash.
9. Server names keep the 20-character limit and the grammar from ADR-0004 and ADR-0011.
10. The kernel splits wire names on the first `__` only when the routing table has no entry. Server names cannot contain underscores, so even then the server part is unambiguous. The routing table is authoritative.
11. The `tool_name_max` setting is removed. ADR-0004 decision 6 (duplicate names within a single server) still applies to original names.

### Resource URIs

12. The kernel's form of a resource URI is `kbi://<server>/<original URI, verbatim>`. Examples:
    - `file:///home/u/notes.md` from server `notes` becomes `kbi://notes/file:///home/u/notes.md`.
    - The template `file:///{path}` becomes `kbi://notes/file:///{path}`. This is still a valid RFC 6570 template, and the client expands it normally.
13. Reversal is textual. The server name is the text between `kbi://` and the next `/`, and the rest of the string is passed to that server unchanged. The server name grammar excludes `/`, so the split is unambiguous. Characters such as `?` and `#` in the original URI are carried through as text and are never interpreted by the kernel.
14. The `resource_scheme` setting remains, with default `kbi`.

### Where rewriting applies

15. Outbound, from server to agent, the kernel rewrites resource URIs in:
    - `resources/list` and `resources/templates/list` results;
    - `resources/read` results, in the `uri` of each content item;
    - `notifications/resources/updated`;
    - `resource_link` content and embedded `resource` content in `tools/call` results, `prompts/get` results, and relayed `sampling/createMessage` requests;
    - references in `completion/complete` requests and results.
16. Inbound, from agent to server, the kernel strips the prefix in:
    - `resources/read`, `resources/subscribe` and `resources/unsubscribe`;
    - `completion/complete` `ref/resource` URIs;
    - `ref/prompt` names, which are reversed through the routing table.
17. Tool arguments are opaque JSON. The kernel never rewrites strings inside tool arguments, nor inside structured tool output (`structuredContent`).
18. Every rewritten `resource_link` and embedded resource carries the original URI in its `_meta` as `dev.kbi/originalUri`. An agent passing a resource to a tool uses that value, which is the form the tool's server expects.
19. Rewriting operates only on content blocks of the types listed above. Blocks of other types, and unknown fields, pass through unchanged.

## Consequences

- Every tool and prompt a server offers reaches agents. Mapped names are less readable, but they are rare and stable, and the original names stay visible.
- Resource templates work through the kernel.
- An agent can read back, subscribe to, and complete against any resource URI it receives through the kernel, whichever message carried it.
- The kernel walks content blocks of known types in results and relayed requests. The cost is bounded and proportional to result size.
- `kbi://` URIs mean nothing outside KBI. A client that opens a `resource_link` directly, for example an `https` link in a browser, needs the original URI, which `_meta` provides.
- `kernel.toml` changes:
  - `tool_name_max` is removed;
  - `max_wire_name` is added;
  - `resource_scheme` keeps its name with a new format.

  The routing module (`names.rs` and the rewrite code in the pipeline) implements decisions 3 to 5 and 12 to 19.

## Alternatives considered

- **Reversible escaping, such as `.` becoming `-2e-`.** Rejected. It does not solve length, and every affected name becomes unreadable in an unpredictable way.
- **Excluding tools that do not fit, with a warning at install.** Rejected. It is more visible than an audit-log entry, but it still removes tools that servers legitimately offer.
- **Unprefixed URIs routed by a lookup table.** Rejected. It fails when two servers expose the same URI, which `file://` makes common.
- **Rewriting `kbi://` strings inside tool arguments.** Rejected. The kernel would be guessing which strings are URIs and would eventually corrupt real data.
- **Percent-encoding only the parts of a template outside its expressions.** Rejected. It is more complex than verbatim prefixing and gives no benefit, because reversal is textual.

## Verification needed

- Confirm the content-block types and URI-bearing fields in MCP 2025-11-25 for tool results, prompt results, sampling requests and completion references, so decisions 15 and 16 are complete.
- Confirm that target clients treat resource URIs as opaque strings. In particular, check that they do not normalize `kbi://notes/file:///x`, which contains `//` in its path, or split on `?` and `#` before sending the URI back.
- Confirm the tool name limits of the LLM APIs behind target clients, to validate the default `max_wire_name` of 64.
- Confirm that `_meta` on tools, prompts, `resource_link` content and embedded resources is preserved by target clients and visible to the model or to the agent's code.
