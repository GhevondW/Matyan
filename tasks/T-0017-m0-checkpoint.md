---
id: T-0017
title: M0 checkpoint with demo script
status: done
milestone: M0
depends_on: [T-0015, T-0016]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Close M0: show the human that the workspace builds and is checked on every OS, then stop for approval (brief, Phase 4 checkpoints).

## Acceptance criteria
- [x] `scripts/check.sh` passes locally and CI is green on all three OSes.
- [x] `demo/m0.sh` (bash, `set -euo pipefail`) builds a release binary, prints `matyan --version` and `matyan --help`, and runs the reference vectors.
- [x] `README.md` has a Build section: prerequisites (rustup, a C compiler, git, Python 3), `scripts/check.sh`, and the crate map of `docs/plan.md`.
- [x] `tasks/LOG.md` has a checkpoint entry, `tasks/BOARD.md` lists every task of the plan, and a summary goes to the human. Work stops until the human approves M0.

## Notes
**Lane:** coordinator. **Owns:** `demo/m0.sh`, `README.md`, `tasks/LOG.md`, `tasks/BOARD.md`.

## Handoff
Done: `demo/m0.sh` builds, lints, tests, runs the binary and verifies the golden vectors.
