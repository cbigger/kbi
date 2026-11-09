# ADR-0023: Remove `tier1_gated` from tiers.yaml

Date: 2026-11-09
Status: Proposed
Amends: ADR-0010 d18 (the `tier1_gated` clause); architecture.md Revision 3 section 8
Source: Phase 1 step 4 implementation review. The section had no defined shape in Revision 3.

## Context

Revision 2 expressed the ADR-0003 core-fs split in `tiers.yaml`. Its `tier1_gated` section listed Tier 1 tools that were visible and callable only to members of a named group:

```yaml
tier1_gated:
  - server: core-fs
    tools: [write_file, execute_command]
    requires_group: kbi-exec
```

ADR-0010 d18 then compiled the core-fs exec gate into the kernel and declared `tiers.yaml` to be placement only. That left `tier1_gated` with nothing to do. It was kept anyway, through one clause: "a `tier1_gated` section, if present, may add gates for other tools but cannot remove the compiled-in one". Revision 3's example shows `tier1_gated: []` without `requires_group`, so the section's shape and meaning were undefined.

Any reading of the section is a per-tool permission model inside a placement file:
- If it gates on `kbi-exec`, the meaning of exec widens from "may write files and run commands through core-fs" to "trusted with dangerous tools in general".
- If it gates on any group, as Revision 2 did, it introduces a per-tool permission dimension based on groups that KBI neither creates nor audits.

Neither is needed. Access to a server is granted per server through `kbi-server-<name>` (ADR-0009). What a tool can then do on the host is bounded by the server's sandbox and by the Unix permissions of the account it runs as (ADR-0003, ADR-0020), which is the point of the agents-as-Linux-users model. Root can still withhold a whole server, or hide a tool from every agent with `hide` (ADR-0015 d8).

## Decision

1. `tier1_gated` is removed from the `tiers.yaml` schema. The file controls placement only: `tier1`, `tier2`, `hide` and `agent_overrides`.
2. The only tool-level gate is the compiled-in exec gate on core-fs `write_file` and `execute_command` (ADR-0010 d18, unchanged in every other respect).
3. A `tier1_gated` key in an existing file produces a warning that it is no longer supported and is otherwise ignored, consistent with how unknown keys are handled (ADR-0018 d13).
4. KBI has no per-tool permissions. If they are ever needed, they are designed as part of the permission model, not as a key in a placement file.

## Consequences

- One fewer authority mechanism to implement, audit and explain. The rule is simple: server groups grant servers, `kbi-exec` grants core-fs writes and commands, and Unix permissions and sandboxes bound everything else.
- Root cannot make one tool of a granted server exec-only. The choices are granting or withholding the server, or hiding the tool from everyone.
- `kbi tier` needs no command for gates.

## Alternatives considered

- **Keep it as extra exec gates.** Rejected. It overloads `kbi-exec` and adds per-tool authority that the MVP does not need.
- **Restore `requires_group` with any group.** Rejected. It adds per-tool permissions based on unmanaged groups, outside ADR-0009's account model.
