---
id: T-0073
title: TUI board and ticket detail
status: todo
milestone: M6
depends_on: [T-0072]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The human's overview: a board of tickets by status category and a detail screen to read and edit one ticket.

## Acceptance criteria
- [ ] `ui/board.rs`: columns by status category (format.md section 9) with counts; selection; filter by text and label; move a ticket to another status with a key, as `docs/spec/ui.md` says.
- [ ] `ui/detail.rs`: title, fields, description, notes, claim, dependencies, links, and a conflict badge that opens the conflict screen; edit title, status and priority in place; edit the description in `$EDITOR` (the TUI suspends and resumes); add a comment.
- [ ] Tests with `TestBackend`: board layout for a seeded state; a move writes the expected change; detail rendering; editing title and priority.
- [ ] `scripts/check.sh` passes.

## Notes
**Lane:** tui-a. **Owns:** `crates/matyan-cli/src/ui/board.rs`, `src/ui/detail.rs`.

## Handoff
Not started.
