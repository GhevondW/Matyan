---
id: T-0073
title: TUI board and ticket detail
status: done
milestone: M6
depends_on: [T-0072]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The human's overview: a board of tickets by status category and a detail screen to read and edit one ticket.

## Acceptance criteria
- [x] `ui/board.rs`: columns by status category (format.md section 9) with counts; selection; filter by text and label; move a ticket to another status with a key, as `docs/spec/ui.md` says.
- [x] `ui/detail.rs`: title, fields, description, notes, claim, dependencies, links, and a conflict badge that opens the conflict screen; edit title, status and priority in place; edit the description in `$EDITOR` (the TUI suspends and resumes); add a comment.
- [x] Tests with `TestBackend`: board layout for a seeded state; a move writes the expected change; detail rendering; editing title and priority.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** tui-a. **Owns:** `crates/matyan-cli/src/ui/board.rs`, `src/ui/detail.rs`.

## Handoff
Done in merge a163055 (matyan-tui): board, detail, inbox, conflict review, 84 tests incl. every ui.md mockup; demo/m6.sh. The sync key is enabled with M3 (T-0076).
