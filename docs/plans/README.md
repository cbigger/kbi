# How phases are planned, built and reported

The working standard for every phase. It is written down here so it holds across sessions.

## Before a phase

1. **A plan document**, `phase-N-plan.md`, drawn from the decision register (`../adr/kbi-decision-register.md`, which decides what is in force; see `../adr/README.md`). It gives:
   - the goal;
   - the sections, which are the commit sequence;
   - the design calls, each with a recommendation;
   - the live-host checks, if the phase has any.
2. **Root reviews and approves the plan**, including its design calls, before any code is written.

## During a phase

3. **One section at a time.** Each section is built, tested, and committed with CI green (`scripts/ci.sh`). Root approves the next section before work on it starts.
4. **Every section report lists the decisions made while building it that the plan did not specify.** These are choices, interpretations, edge-case behaviour, names, and anything changed from the plan. Each item says what was decided, and why where it is not obvious. Open questions found along the way are listed with a proposal.
5. **The same decisions are written to the plan's "Decisions made during implementation" section**, under the section's heading, in the same or the next commit. The repository keeps them, whatever happens to the conversation.
6. **Larger or blocking issues pause the work.** A problem that changes the plan's scope, a decision only root can make, or anything that cannot be settled with a sensible default is brought back for discussion before coding continues. Small calls with a conventional answer are made, then reported under item 4.
7. **Reports are factual.** Test failures are reported with what failed, including mistakes in the tests themselves. Counts and claims are checked before they are reported, and corrected when they turn out wrong.

## Changing decisions

8. **A decision that changes an ADR's decision gets a new ADR**, with the header and register updates in `../adr/README.md`, which `scripts/check-adr-headers.py` checks in CI. A detail that only fills a gap goes in the plan's decisions log, and into register section 26 at the end of the phase if later phases build on it.

## Closing a phase

9. **A review pass:**
   - every decision is in the right place (an ADR, register section 26, or the plan's log);
   - `architecture.md` matches the code, including its source tree and phase status;
   - the README status is current.
10. **Live-host checks** run in a disposable VM (`../../scripts/live/`), and their results are recorded in `scripts/live/README.md`. A live run is verification, not use of the platform.
11. **The next phase's plan** is written and presented, starting again at item 1.
