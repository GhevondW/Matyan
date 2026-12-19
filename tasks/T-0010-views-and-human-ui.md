---
id: T-0010
title: Design generated views and choose the human UI
status: done
milestone: P1
depends_on: [T-0005, T-0006, T-0013]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Open questions 7 and 11. Decide the format of the generated Markdown views and how hand edits are detected and turned into ops. Choose between a TUI and a small local web board for M6.

## Acceptance criteria
- [x] View format: file layout, frontmatter fields, body sections; which fields can be edited by hand and which are read-only.
- [x] Hand-edit detection: how the generator records what it wrote (a hash or a copy), when edits are noticed (a watcher, the next command, sync), how a diff becomes ops, and what happens when both the view and the state changed.
- [x] Human UI: TUI and local web board compared on effort, dependencies, the inbox, the sync button, the conflict-review screen from T-0013, and use over SSH; a recommendation.
- [x] Proposed ADR(s); the views and UI sections of `docs/architecture/ARCHITECTURE.md` are written.

## Notes

## Handoff
Done under the fast track (the human's instruction, 2026-12-20, see `docs/architecture/clarifications.md`): the decisions are ADRs in `docs/adr/` and the details are in `docs/spec/`. The Phase 1 gate was waived by the human. Covered by ADR-0012, ADR-0013, format.md 12, ui.md.
