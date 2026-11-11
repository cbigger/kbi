# ADR-0027: kbi-apply's YAML rule, and the kernel's generated catalog

Date: 2026-11-11
Status: Proposed
Amends: ADR-0010 d3 (the ownership table gains the catalog), d6 (the approval record gains the catalog fields), d7 (the YAML rule is scoped to package content)
Source: Phase 4 planning (docs/plans/phase-4-plan.md, design decisions 1 and 2)

## Context

**kbi-apply and YAML.** ADR-0010 d7 says kbi-apply parses no YAML. The rule exists to keep package-supplied YAML, which is untrusted, out of root's process. But kbi-apply must read approval records to check every request (ADR-0008 d4), and approval records are YAML (architecture.md 10.1). Approval records are written by root, through the CLI.

**How the kernel learns installed servers.** The kernel's catalog of servers needs, for each installed server:
- its summary and skill URI;
- its ring, session cap and instancing.

The summary and skill URI come from the package's manifest. The other fields come from the approval record, which is 0600 root, so the kernel cannot read it. The catalog must also survive kernel restarts, so a notification alone is not enough. Since Phase 1 the kernel has known only the shipped servers.

## Decision

### The YAML rule

1. kbi-apply parses no package-supplied YAML: no manifest, and nothing else read from a package or from quarantine. It does parse root-authored records, including YAML approval records. Root-authored inputs are trusted; package content is not.

### The approval record carries the catalog fields

2. The approval record gains `summary` and `skill_uri`. At install and update, the CLI fills them from the registry's validation of the manifest. Root sees the summary in the install review (ADR-0010 d14, architecture.md 10.5) and approves the record. Every field the kernel's catalog needs then comes from a root-authored record, and kbi-apply never has to read a manifest.

### The generated catalog

3. kbi-apply writes `/etc/kbi/generated/catalog.json`, mode 0640, owner root, group `kbi-kernel`. It is written on every install, update and uninstall, using the same atomic writer, with its hash recorded like every other output (ADR-0008 d12 to d14). It is derived from the approval records, and it lists each installed server with:
   - its summary and skill URI;
   - its ring, session cap (`max_sessions`) and instancing.

   Shipped servers are not listed; the kernel knows them itself.
4. Before writing, kbi-apply checks every entry:
   - the name follows the server-name grammar and is not a shipped name;
   - the ring is 0, 1 or 2;
   - the session cap is a positive integer;
   - the instancing is `shared` or `per-agent`;
   - the summary is a single line of at most 120 characters with no control characters;
   - the skill URI starts with `skill://<server>/`.

   An approval record that fails is reported and left out of the catalog.
5. The kernel reads the catalog at startup and on each `server-changed` notification. It treats the file as input to check, not as trusted state:
   - it refuses a file over 1 MiB;
   - it parses the JSON strictly;
   - it checks every entry again, and skips and logs an invalid one;
   - it sanitizes summaries again when building KBI instructions (ADR-0019 d9);
   - an unreadable or invalid file keeps the catalog already loaded, or the shipped servers alone at startup.
6. Notifications on the control socket carry no catalog data. They only make the kernel read the file again. The control socket accepts only uid 0 peers (ADR-0009 d12), so only root can cause a reload.

## Consequences

- The catalog has one writer, root-sourced contents, a check on each side, and a trigger that can only cause a re-read. An unprivileged process, a server or an agent cannot change what the kernel routes to or what it tells agents.
- The kernel never parses package YAML for the catalog, and the catalog survives restarts.
- Approval records gain two fields, and the CLI must fill them at install and update (Phase 7).
- Agent-gateway may keep reading summaries from installed manifests (register section 26, item 3). They are the same text root approved.

## Alternatives considered

- **Approval records in TOML.** Rejected: TOML or YAML for a root-authored record makes no difference to the threat the rule addresses.
- **The kernel parses installed manifests itself, with approval fields sent in notifications.** Rejected. Untrusted YAML would be parsed in the kernel, and the approval fields would be lost on every kernel restart.
- **Catalog readable by every account (0644).** Rejected as the default. Nothing in it is secret, but only the kernel needs it.
