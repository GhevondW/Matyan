---
id: T-0074
title: TUI inbox and conflict review
status: todo
milestone: M6
depends_on: [T-0072]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The human's decision screen (requirement R1, D8, D13): everything that waits for the human, with conflicts fixed in a few keys.

## Acceptance criteria
- [ ] `ui/inbox.rs`: unanswered asks, unresolved conflicts and tickets in review; answer an ask by picking an option or typing text.
- [ ] `ui/conflict.rs`: candidates side by side with actor, HLC and value (for a description conflict, both texts with the differences marked); the choices of `docs/spec/ui.md` (keep, take ours, take theirs, edit, delete the ticket) through the engine's `resolve` (T-0065), saved as ui.md describes, so the result becomes the current state; working through many conflicts at once as ui.md describes; the item then leaves the inbox.
- [ ] Tests with `TestBackend`: inbox rendering; each conflict choice writes the expected change; several conflicts saved together; answering an ask.
- [ ] `scripts/check.sh` passes.

## Notes
**Lane:** tui-b. **Owns:** `crates/matyan-cli/src/ui/inbox.rs`, `src/ui/conflict.rs`.
**Read:** `docs/spec/ui.md`; `docs/architecture/clarifications.md` (R1).

## Handoff
Not started.
