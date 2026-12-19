---
id: T-0001
title: Bootstrap the repository skeleton and task tracking
status: done
milestone: P0
depends_on: []
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Phase 0 of the brief: create the repo skeleton and the local Markdown task tracking, and create the Phase 1 tasks. No product code.

## Acceptance criteria
- [x] `README.md` (short), `CLAUDE.md`, `docs/` and `tasks/` exist.
- [x] `docs/BRIEF.md` holds the brief verbatim.
- [x] `CLAUDE.md` holds the working rules of section 7 verbatim, a pointer to `docs/BRIEF.md` and the current phase.
- [x] `tasks/README.md` documents an importable task format; `tasks/BOARD.md` and `tasks/LOG.md` exist.
- [x] The Phase 1 tasks exist (T-0002 to T-0013), each with acceptance criteria and dependencies.
- [x] Asked for during Phase 0: the human's conflict and validity requirements are recorded in `docs/architecture/clarifications.md` (R1, R2), and a draft overview diagram is in `docs/architecture/ARCHITECTURE.md`.
- [x] Gate 0 approved by the human (2026-12-20).

## Notes
- The initial commit already had an MIT `LICENSE`. It is left as is; T-0004 reviews it (open question 12).
- Phases before implementation use milestones `P0` to `P3`.

## Handoff
Done. Gate 0 approved on 2026-12-20, with the fast track (see `docs/architecture/clarifications.md`). Committed as the Phase 0 commit.
Files: README.md, CLAUDE.md, docs/BRIEF.md, docs/adr/README.md, docs/architecture/ARCHITECTURE.md, docs/architecture/clarifications.md, tasks/README.md, tasks/BOARD.md, tasks/LOG.md, tasks/T-0001 to T-0013.
