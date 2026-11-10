# ADR-0015: Server listings and live tools

Date: 2026-11-05
Status: Proposed
Amended by: ADR-0018 (d2); ADR-0019 (d4)
Supersedes: ADR-0001 decision 5 (manifest snapshot as the pre-connection listing); the `arguments:` tool declarations in architecture.md Revision 2 section 4 and the snapshot description in section 4.1; step 9 of the boot sequence in section 10
Amends: ADR-0007 decisions 8 and 9 (control sessions for any server), ADR-0010 decisions 12 and 14 (registry snapshots, kernel loading the listing at install), Revision 2 sections 7 (tiers.yaml), 10.1 and 11
Source: audit finding A6 (kbi-audit-2026-10-20.md)

## Context

Manifests declare tools in a KBI-specific `arguments:` map: type, description and required flag per argument. They do not use MCP's JSON Schema `inputSchema`. Revision 2 shows agents tools taken from the manifest until a server first connects. That form cannot express nested objects, arrays or enums, and no conversion to `inputSchema` is defined. Agents would see incomplete schemas.

On first connection the live listing replaces the manifest's, so a server can offer tools that were not declared at install. This is mainly a correctness question:

- Tools run inside the server's sandbox, which is the security boundary whatever the tool list says.
- Sampling and elicitation are denied by default for tools the approval does not name (ADR-0007).
- Remote servers change their tool lists at any time and announce it with `list_changed`.
- A new package version is re-approved (ADR-0010).

## Decision

### Manifests

1. Manifests no longer declare tool schemas. The `tools:` section becomes optional. Each entry has:
   - `name`;
   - `description`;
   - optional `sampling` and `elicitation` flags.

   It is used for the install review and to name tools in sampling and elicitation scope. The `arguments:` map is removed from the manifest schema.

### Cached live listings

2. Listings come only from servers. The kernel stores each server's most recent live `tools/list`, `prompts/list`, `resources/list` and `resources/templates/list` results, with every page, in its own state directory (`/var/lib/kbi/kernel/listings/<server>.json`). The kernel updates the cache on every live listing and after every `list_changed` notification.
3. After the install notification (ADR-0010 decision 14 step 6), the kernel connects to the new server once to fill the cache. If this fails, for example because a remote server has not yet been authorized, the kernel logs it and fills the cache on the first real connection.
4. While a server is not connected, the kernel answers from the cache:
   - the Tier 2 namespace summary in system prompts;
   - Tier 1 and promoted-server tool listings;
   - `list_namespace_tools`.
5. If a server has no cached listing:
   - `list_namespace_tools` for that server connects lazily and returns live data;
   - Tier 1 and promoted servers without a cache are connected when an agent connects;
   - the Tier 2 summary uses the manifest's description.

### Live tools

6. Agents see the server's live tools, prompts and resources, subject to tiers and wire-name mapping (ADR-0013). Tools that the approval does not name receive no sampling or elicitation.
7. `kbi doctor` and the audit log list tools and prompts that appeared since install, compared with the manifest's declared names. This is for information only.
8. `tiers.yaml` gains an optional per-server `hide` list of original tool or prompt names. Hidden tools are neither listed nor callable through the kernel. This is root's choice. KBI never hides tools by itself.

### Control sessions

9. The kernel may open a control session (ADR-0007 decision 8) to any server, not only system servers. A control session advertises no client capabilities, so it can never carry sampling, elicitation or roots. It is used only for listings and health. It is opened when needed, idle-released like any other session, and does not count toward the session cap. The listing connection in decision 3 and listing refreshes for servers with no agent session use it.

## Consequences

- Agents always see real schemas, either live or from the most recent live listing.
- Package authors no longer duplicate tool schemas in the manifest.
- Remote servers whose tools change continue to work.
- The kernel gains a small state directory for listing caches. This is kernel-owned state, not a security-relevant file in the ADR-0010 table.
- The registry keeps manifests for install review and the catalog, but no longer provides listing snapshots to the kernel.
- The kernel's routing table is seeded from caches at startup instead of from manifest snapshots.

## Alternatives considered

- **Run each server once at install inside its sandbox to record the listing.** Rejected as the only mechanism. Many servers need configuration or authorization first. The post-install connection in decision 3 achieves the same result where it can.
- **Convert `arguments:` to JSON Schema.** Rejected. It duplicates what servers already provide and is lossy.
- **Hide live tools not declared at install, or flag them for approval.** Rejected. It breaks remote servers and adds approval steps without adding a security boundary, since the sandbox is the boundary.

## Verification needed

- Confirm that every listing method's pagination (`nextCursor`) is handled when the cache is filled. The current kernel does not paginate.
- Confirm cache behaviour when a server's protocol version changes the listing shape between versions.
