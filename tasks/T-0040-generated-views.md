---
id: T-0040
title: Generated Markdown views
status: done
milestone: M1
depends_on: [T-0038, T-0039]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The gitignored Markdown files that agents and editors read and grep (format.md section 12, D12), regenerated after every write.

## Acceptance criteria
- [x] `views.rs`: `<ticket-id>.md` for every ticket that isn't deleted, and `INDEX.md`, in the layout of section 12 under `<manifest dir>/.matyan/views/`; `.generated.json` with each view's SHA-256 and description head; views of deleted tickets removed; only changed tickets rewritten, plus a full regeneration; atomic writes.
- [x] Frontmatter values are quoted when needed (titles with `: `, `#`, quotes or leading spaces) and lists use flow form, so T-0041 can parse them back exactly.
- [x] Regeneration and atomicity follow runtime.md's view section: under `views.lock`; only tickets whose `seq` moved, plus `INDEX.md`; everything after a new `epoch`; both the new and the previous hash recorded; a view whose hash matches neither (an edit not yet imported) is never overwritten.
- [x] `crates/matyan-engine/tests/views.rs`: golden output for a full ticket; `INDEX.md`; a deleted ticket's view removed; regenerating twice changes no byte and rewrites no file; awkward titles.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** engine-a. **Owns:** `crates/matyan-engine/src/views.rs`, `tests/views.rs`.
**Read:** format.md 12; `docs/spec/runtime.md` (view hand-edit ingestion); D12.

## Handoff
Done in merge d5f57c5 (engine and M1 CLI): 276 workspace tests pass; demo/m1.sh runs end to end in dir mode, and branch mode works through matyan-git.
