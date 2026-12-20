---
id: T-0070
title: Switch Matyan to track itself
status: done
milestone: M5
depends_on: [T-0069]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Matyan's own tasks move from `tasks/*.md` into Matyan, on the `matyan-data` branch of this repository (brief, M5).

## Acceptance criteria
- [x] The human approves the switch and the new session-routine text before anything changes.
- [x] `matyan init` in this repo with `branch:matyan-data` and prefix `mt`; `.matyan.toml` committed on `main`.
- [x] `matyan import` brings in every task of `tasks/`; `matyan list` matches `tasks/BOARD.md` (aliases, titles, statuses); `matyan next` returns a sensible task.
- [x] `.mcp.json` registers `matyan mcp` for agent sessions in this repo.
- [x] The session routine in `CLAUDE.md` and `tasks/README.md` carry the approved text: Matyan is the tracker; `tasks/*.md` are frozen history.
- [x] `matyan link scan` links the existing commits that carry `Ticket: T-NNNN` trailers.
- [x] `matyan sync` pushes `matyan-data`, after asking the human, because it creates a new remote branch.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** coordinator. **Owns:** `.matyan.toml`, `.mcp.json`, `CLAUDE.md`, `tasks/README.md`, `tasks/BOARD.md`.

## Handoff
Done in commit e220d97 and the following syncs: init in branch mode (prefix mt), all 76 task files imported with T-ID aliases, commit trailers linked, .mcp.json, CLAUDE.md routine. From here on Matyan is the tracker; this file is frozen history.
