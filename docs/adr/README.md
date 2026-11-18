# Decision records

This directory holds KBI's architecture decision records (ADRs) and the register of decisions in force.

## What to read, in order

1. **`kbi-decision-register.md` decides what is in force.** It lists the current form of every decision by topic, citing its source as `ADR-number dN`. Its section 25 lists superseded and rejected decisions that must not be carried forward.
2. **The ADRs record why.** Read an ADR for its context, reasoning and alternatives. Do not read it as a statement of current behaviour unless the register agrees. An ADR's `Amended by:` and `Superseded in part by:` header lines name the later ADRs that changed it. Check them before relying on any decision in it.
3. **`../architecture.md` (Revision 3) is the synthesis**, consistent with the register. Where the two disagree, the register is right and the architecture document needs fixing.
4. **`../plans/phase-N-plan.md`** is the working document for a phase. It is drawn from the register before coding starts, and is what implementation follows. `../plans/README.md` sets out how phases are planned, built and reported.

## Files

- `kbi-adr-package-1.md`: ADR-0001 to ADR-0006, the first package.
- `ADR-0007-*.md` onwards: one file per ADR.
- `kbi-audit-2026-10-20.md`: the audit that led to Revision 3.
- `kbi-decision-register.md`: the decisions in force.

## Rules for changing decisions

- **ADR text is never edited.** A changed decision gets a new ADR that names what it amends or supersedes in its own `Amends:` or `Supersedes:` header.
- **The same commit also:**
  - adds an `Amended by:` or `Superseded in part by:` line, with the decision numbers, to the header of every ADR it changes. This header metadata is the only edit an existing ADR receives. `scripts/check-adr-headers.py`, run in CI, fails if one is missing;
  - updates the register: the current form in its topic section, and the old form in section 25;
  - updates `architecture.md` wherever it states the old decision, and adds the new ADR to Appendix B.
- **Every decision made while planning or implementing a phase gets an ADR,** however small, including details that only fill a gap (root's rule, 2026-11-17). Each section gets one ADR listing its decisions; root's decisions on a plan's design calls are recorded before coding starts. See `../plans/README.md`, items 5 and 8. Register section 26 takes no new items; it keeps the details recorded before this rule.
