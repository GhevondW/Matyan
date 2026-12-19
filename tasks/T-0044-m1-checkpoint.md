---
id: T-0044
title: M1 checkpoint with demo script
status: done
milestone: M1
depends_on: [T-0027, T-0028, T-0041, T-0043]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Close M1: Matyan works on one machine, proven by the vectors and the property tests, and the human can try it. Then stop for approval.

## Acceptance criteria
- [x] `scripts/check.sh` passes and CI is green on all three OSes.
- [x] `demo/m1.sh`, in temp directories: a code repo with `matyan init` in `branch:` mode; three tickets created, edited, commented on and linked by a dependency; `list`, `show`, `search`; a view printed, edited by hand, and the resulting change shown; the code repo's `git status` unchanged; the pending change files listed in the data dir `<git common dir>/matyan/data/`, and `git log matyan-data` showing only the init commit; then the same steps in `dir:` mode.
- [x] `README.md` gets a quick start. The spec changes proposed in the Handoffs of M1 tasks are listed for the human; `docs/spec/` is edited only after approval.
- [x] `tasks/LOG.md` and `tasks/BOARD.md` updated, a summary given, and work stops until the human approves M1.

## Notes
**Lane:** coordinator. **Owns:** `demo/m1.sh`, `README.md`, `tasks/LOG.md`, `tasks/BOARD.md`.

## Handoff
Done in merge d5f57c5 (engine and M1 CLI): 276 workspace tests pass; demo/m1.sh runs end to end in dir mode, and branch mode works through matyan-git.
