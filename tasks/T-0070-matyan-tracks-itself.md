---
id: T-0070
title: Switch Matyan to track itself
status: todo
milestone: M5
depends_on: [T-0069]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Matyan's own tasks move from `tasks/*.md` into Matyan, on the `matyan-data` branch of this repository (brief, M5).

## Acceptance criteria
- [ ] The human approves the switch and the new session-routine text before anything changes.
- [ ] `matyan init` in this repo with `branch:matyan-data` and prefix `mt`; `.matyan.toml` committed on `main`.
- [ ] `matyan import` brings in every task of `tasks/`; `matyan list` matches `tasks/BOARD.md` (aliases, titles, statuses); `matyan next` returns a sensible task.
- [ ] `.mcp.json` registers `matyan mcp` for agent sessions in this repo.
- [ ] The session routine in `CLAUDE.md` and `tasks/README.md` carry the approved text: Matyan is the tracker; `tasks/*.md` are frozen history.
- [ ] `matyan link scan` links the existing commits that carry `Ticket: T-NNNN` trailers.
- [ ] `matyan sync` pushes `matyan-data`, after asking the human, because it creates a new remote branch.
- [ ] `scripts/check.sh` passes.

## Notes
**Lane:** coordinator. **Owns:** `.matyan.toml`, `.mcp.json`, `CLAUDE.md`, `tasks/README.md`, `tasks/BOARD.md`.

## Handoff
Next: switch this repository to Matyan (branch mode, import tasks/, .mcp.json, CLAUDE.md), after T-0076.
