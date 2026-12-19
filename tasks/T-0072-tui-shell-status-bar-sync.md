---
id: T-0072
title: TUI app shell, status bar and sync key
status: done
milestone: M6
depends_on: [T-0071]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
`matyan ui` (D13): a ratatui terminal app with screens, a status bar that always shows the sync state (brief section 4), and a sync key.

## Acceptance criteria
- [x] `cmd/ui.rs` starts the app; the terminal is restored on exit, on panic and on Ctrl-C.
- [x] `ui/app.rs`: an event loop with a tick; a screen stack routing to the board, detail, inbox and conflict screens (stubs until T-0073 and T-0074); the refresh rules of `docs/spec/ui.md`, so agents' changes appear; its trust and invalid-data screens (read-only when untrusted, the `doctor` findings when the data is blocked).
- [x] `ui/keys.rs`: the key map of `docs/spec/ui.md` and a help overlay.
- [x] `ui/statusbar.rs`: project, data mode, pending changes, ahead and behind, last fetch time, unresolved conflicts and unanswered asks.
- [x] `ui/sync.rs`: the sync key runs the engine's sync on a background thread, shows progress and then the report or the error, and never blocks the UI.
- [x] Tests with ratatui's `TestBackend`: status bar text for given states; the help overlay; key handling as a state machine without a terminal; a sync result shown.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** tui. **Owns:** `crates/matyan-cli/src/cmd/ui.rs`, `src/ui/mod.rs`, `src/ui/app.rs`, `src/ui/keys.rs`, `src/ui/statusbar.rs`, `src/ui/sync.rs`.
**Dependencies:** `ratatui`, `crossterm`.
**Read:** `docs/spec/ui.md`; D13.

## Handoff
Done in merge a163055 (matyan-tui): board, detail, inbox, conflict review, 84 tests incl. every ui.md mockup; demo/m6.sh. The sync key is enabled with M3 (T-0076).
