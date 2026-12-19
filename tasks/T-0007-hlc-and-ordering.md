---
id: T-0007
title: Design the HLC, op ordering and clock-skew handling
status: done
milestone: P1
depends_on: [T-0002, T-0003]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Open question 4. Specify the hybrid logical clock that orders all ops, with ties broken by actor ID, and decide how clock skew between machines is handled.

## Acceptance criteria
- [x] The algorithm: physical and logical parts, the update on a local event and on folding in remote ops, and how the clock persists across restarts and is shared between processes on one machine.
- [x] A text encoding that sorts correctly as a string (file names may use it), and the total order including the actor tie-break.
- [x] Clock skew: what happens when a machine's clock is ahead or behind; a bound on accepted drift and what happens beyond it (warn, refuse, clamp); the effect on last-writer-wins and on claim order.
- [x] Proposed ADR; the ordering section of `docs/architecture/ARCHITECTURE.md` is written.

## Notes

## Handoff
Done under the fast track (the human's instruction, 2026-12-20, see `docs/architecture/clarifications.md`): the decisions are ADRs in `docs/adr/` and the details are in `docs/spec/`. The Phase 1 gate was waived by the human. Covered by ADR-0005, ADR-0006, format.md 5-6.
