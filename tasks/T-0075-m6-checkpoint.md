---
id: T-0075
title: M6 checkpoint with demo script
status: todo
milestone: M6
depends_on: [T-0073, T-0074]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Close M6 and the planned implementation: the human runs Matyan from a TUI with a board, an inbox, conflict review and a sync key. Then stop for approval.

## Acceptance criteria
- [ ] `scripts/check.sh` passes and CI is green on all three OSes.
- [ ] `demo/m6.sh` seeds a project with tickets, a conflict from two simulated machines and an ask, prints a short walkthrough of the keys, and starts `matyan ui`.
- [ ] `README.md` gets a UI section with a text capture of the board.
- [ ] A summary of the whole implementation and the open issues (as Matyan tickets) goes to the human; `tasks/BOARD.md` or its Matyan successor is current; work stops until the human approves M6.

## Notes
**Lane:** coordinator. **Owns:** `demo/m6.sh`, `README.md`.

## Handoff
Not started.
