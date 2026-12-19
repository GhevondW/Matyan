---
id: T-0008
title: Design description-text merge and claim leases
status: done
milestone: P1
depends_on: [T-0006, T-0007]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Open questions 5 and 6. Specify the two merge rules that are not simple: description text (3-way merge; if hunks overlap, the later one wins and the other is kept as a revision comment), and claims (earliest HLC wins) with leases while sync is manual.

## Acceptance criteria
- [x] Description: what an edit op carries (full text, base revision, or a patch), how the fold finds the common base, which diff algorithm and granularity (line or word), and why the result is the same in every op order. Alternatives considered: a text CRDT, plain last-writer-wins with history.
- [x] Claims: lease length and renewal; what "expired" means across machines whose clocks and sync times differ; how the losing agent is told on its next tool call; release; the optional "sync before claim" setting.
- [x] Each rule has worked examples, including the conflict cases that become Phase 2 test vectors.
- [x] Proposed ADR(s); the merge-rules section of `docs/architecture/ARCHITECTURE.md` is written.
- [x] Any challenge to a brief decision in this area is stated with reasons.

## Notes
Each rule should also say which outcomes count as a conflict to show the human (input to T-0013).

## Handoff
Done under the fast track (the human's instruction, 2026-12-20, see `docs/architecture/clarifications.md`): the decisions are ADRs in `docs/adr/` and the details are in `docs/spec/`. The Phase 1 gate was waived by the human. Covered by ADR-0007, format.md 8.5-8.6.
