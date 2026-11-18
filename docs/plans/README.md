# How phases are planned, built and reported

The working standard for every phase. It is written down here so it holds across sessions.

## Before a phase

1. **A plan document**, `phase-N-plan.md`, drawn from the decision register (`../adr/kbi-decision-register.md`, which decides what is in force; see `../adr/README.md`). It gives:
   - the goal;
   - the sections, which are the commit sequence;
   - the design calls, each with a recommendation;
   - the live-host checks, if the phase has any.
2. **Root reviews and approves the plan**, including its design calls, before any code is written. Root's decisions on the design calls are recorded in an ADR before coding starts (item 8).

## During a phase

3. **One section at a time.** Each section is built, tested, and committed with CI green (`scripts/ci.sh`). Root approves the next section before work on it starts.
4. **Every section report lists the decisions made while building it that the plan did not specify.** These are choices, interpretations, edge-case behaviour, names, and anything changed from the plan. Each item says what was decided, and why where it is not obvious. Open questions found along the way are listed with a proposal.
5. **Every decision is recorded in an ADR** (root's rule, 2026-11-17). This covers root's decisions and those made while building, however small, including details that only fill a gap. There is no class of decision that is recorded only in a plan.
   - Each section gets one ADR, "Decisions made while implementing Phase N section M", listing that section's decisions. It is committed with the section, or before it. ADR-0029 to ADR-0032 are examples.
   - A decision root makes before coding, such as an answer to a scope question, goes in that section's ADR, marked as root's. A decision large enough to stand alone may get its own ADR instead (as ADR-0028 did).
   - The ADR's `Amends:` line names every earlier decision it changes or makes specific, and the same commit makes the updates in item 8.
   - The plan's "Decisions made during implementation" section keeps the same list, under the section's heading, as the working record, and points to the ADR. Where the two differ, the ADR is right.
   - A notice, a gap or a direction that decides nothing, such as `../notes/firewall-and-direct-mode-ports.md`, may be a note instead, if root says so.
6. **Larger or blocking issues pause the work.** A problem that changes the plan's scope, a decision only root can make, or anything that cannot be settled with a sensible default is brought back for discussion before coding continues. Small calls with a conventional answer are made, then reported under item 4.
7. **Reports are factual.** Test failures are reported with what failed, including mistakes in the tests themselves. Counts and claims are checked before they are reported, and corrected when they turn out wrong.

## Changing decisions

8. **Every new ADR comes with its updates, in the same commit** (`../adr/README.md`):
   - an `Amended by:` or `Superseded in part by:` line, with the decision numbers, on every ADR it changes; `scripts/check-adr-headers.py` checks this in CI;
   - the register: the current form in its topic section, and the old form in section 25;
   - `architecture.md` wherever it states the old decision, its revision notes, and Appendix B.

   Register section 26 takes no new items: it keeps the details recorded before this rule.

## Closing a phase

9. **A review pass:**
   - every decision of the phase is in an ADR, with its header lines, register entries and `architecture.md` updates (items 5 and 8), and the plan's log points to it;
   - `architecture.md` matches the code, including its source tree and phase status;
   - the README status is current.
10. **Live-host checks** run in a disposable VM (`../../scripts/live/`), and their results are recorded in `scripts/live/README.md`. A live run is verification, not use of the platform.
11. **The next phase's plan** is written and presented, starting again at item 1.
