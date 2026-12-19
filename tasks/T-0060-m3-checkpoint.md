---
id: T-0060
title: M3 checkpoint with demo script
status: done
milestone: M3
depends_on: [T-0057, T-0058, T-0059]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Close M3: several machines share a project through git, invalid data is never merged, and the human can watch it happen. Then stop for approval.

## Acceptance criteria
- [x] `scripts/check.sh` passes and CI is green on all three OSes.
- [x] `demo/m3.sh`, in temp directories: a bare remote and two machines (separate Matyan homes and clones); A creates tickets and syncs, B syncs and lists them; both change the same ticket's status and sync; the same conflict shows on both; a tampered file pushed to the remote is refused by `sync`, and `doctor` explains it; `status` before and after.
- [x] `README.md` gets a sync section; proposed changes to `docs/spec/runtime.md` are listed for the human.
- [x] `tasks/LOG.md` and `tasks/BOARD.md` updated, a summary given, and work stops until the human approves M3.

## Notes
**Lane:** coordinator. **Owns:** `demo/m3.sh`, `README.md`, `tasks/LOG.md`, `tasks/BOARD.md`.

## Handoff
Done in merge 39e0d91 (sync): Engine::sync per runtime.md 10 for branch and repo mode, status, sync before claim, doctor git checks; 32 tests with local bare remotes (three machines syncing concurrently); demo/m3.sh. CI green on Linux, macOS and Windows.
