---
id: T-0041
title: Hand-edited views turned into changes
status: done
milestone: M1
depends_on: [T-0040]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
When someone edits a generated view by hand, turn the difference into ops before the next command (format.md section 12), merged like any other concurrent edit.

## Acceptance criteria
- [x] `viewedit.rs`, called by the hook in `refresh`, follows runtime.md's view section: under `views.lock` (skip the round if it is busy), stat every view, hash only those whose size or mtime changed, treat a changed view at least 1 second old as a hand edit, and write one change per view through the write path (`set` for changed scalars, `add` and `remove` for set differences, `desc` with `base` = the recorded head), with the extra actor key `"via": "view"`; then regenerate the view.
- [x] Edits wait while the project is untrusted.
- [x] Edits to read-only parts are ignored with a warning. An unparsable view gives a warning on every command and no ops, and is left alone until fixed. A deleted view file is regenerated; it never deletes the ticket. Rejections are returned to the caller, so MCP can send its `view_rejected` notice.
- [x] `crates/matyan-engine/tests/viewedit.rs`: a title edit writes one `set`; a label added and a dependency removed; a description edit concurrent with another replica's description change merges per 8.5; an edit of the `claim:` line ignored with a warning; broken frontmatter; a deleted view file.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** engine-a. **Owns:** `crates/matyan-engine/src/viewedit.rs`, `tests/viewedit.rs`.
**Read:** format.md 12; `docs/spec/runtime.md` (view hand-edit ingestion); the view-edit rules in `docs/spec/mcp.md`.

## Handoff
Done in merge d5f57c5 (engine and M1 CLI): 276 workspace tests pass; demo/m1.sh runs end to end in dir mode, and branch mode works through matyan-git.
