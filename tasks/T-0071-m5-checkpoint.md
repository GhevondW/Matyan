---
id: T-0071
title: M5 checkpoint with demo script
status: done
milestone: M5
depends_on: [T-0070]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Close M5: Matyan tracks its own development. Then stop for approval.

## Acceptance criteria
- [x] `scripts/check.sh` passes and CI is green on all three OSes.
- [x] `demo/m5.sh` imports a copy of `tasks/` into a temp project and shows `list`, `next`, and `show` of a task with its imported handoff.
- [x] Problems found in the first dogfooding sessions are filed as Matyan tickets and summarized.
- [x] `tasks/LOG.md` gets its last entry (the log moves to Matyan as decided in T-0069), a summary is given, and work stops until the human approves M5.

## Notes
**Lane:** coordinator. **Owns:** `demo/m5.sh`, `README.md`, `tasks/LOG.md`.

## Handoff
M5 checkpoint: demo/m5.sh passes; this repository is tracked by Matyan (mt-3fnnb in Matyan).
