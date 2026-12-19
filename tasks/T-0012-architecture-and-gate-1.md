---
id: T-0012
title: Consolidate ARCHITECTURE.md and prepare Gate 1
status: done
milestone: P1
depends_on: [T-0004, T-0005, T-0006, T-0007, T-0008, T-0009, T-0010, T-0011, T-0013]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Make `docs/architecture/ARCHITECTURE.md` one coherent document and give the human a complete Gate 1 package.

## Acceptance criteria
- [x] ARCHITECTURE.md covers components, data flow, the sync procedure, failure modes, trade-offs and the alternatives considered, and agrees with every ADR. The overview diagram is updated to match the decisions.
- [x] Components include the agent workflow at the architecture level (`next`, claims, handoff and resume, the inbox, commit-trailer links); exact tool schemas are left to Phase 2.
- [x] All 12 open questions in section 5 of the brief, and R1 and R2 in `clarifications.md`, are either answered or listed as unresolved.
- [x] The index in `docs/adr/README.md` lists every ADR with its status.
- [x] An explicit list of everything still unresolved.
- [x] A LOG entry and the Gate 1 summary are written; work stops for approval.

## Notes

## Handoff
Done under the fast track (the human's instruction, 2026-12-20, see `docs/architecture/clarifications.md`): the decisions are ADRs in `docs/adr/` and the details are in `docs/spec/`. The Phase 1 gate was waived by the human. Covered by ARCHITECTURE.md and its Unresolved list.
