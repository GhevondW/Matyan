---
id: T-0069
title: Import of tasks Markdown files
status: done
milestone: M5
depends_on: [T-0068]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
`matyan import` reads the task files of `tasks/` (format in `tasks/README.md`) into a Matyan project, so that Matyan can track itself.

## Acceptance criteria
- [x] `import.rs` parses task files exactly as `tasks/README.md` defines them (frontmatter keys in order, quoted titles, flow lists, the four sections) and reports every file it can't parse without importing anything (all or nothing).
- [x] Mapping, recorded in the Handoff for the docs: title; status mapped onto the default statuses; milestone as a label; `depends_on` as `deps`; Goal, Acceptance criteria and Notes as the description; the Handoff as a `handoff` note unless it is "Not started."; the `T-NNNN` ID as an alias that the CLI, MCP and `link scan` accept (alias lookup added to `read.rs`).
- [x] Imported changes get normal HLCs: format.md section 5 forbids a replica writing an HLC older than one it holds. `created` and `updated` are kept as extra fields, not as timestamps.
- [x] Re-running the import changes nothing for tasks already imported; `--dry-run` prints what would be written; what happens to `tasks/LOG.md` is decided and recorded.
- [x] `matyan import` per `docs/spec/cli.md`.
- [x] Tests: `crates/matyan-engine/tests/import.rs` over fixtures in `crates/matyan-engine/tests/fixtures/tasks/` (copies of real task files, a quoted title, an empty `depends_on`, CRLF line endings, a broken file); and an import of the repository's real `tasks/` into a temp project with every task present.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** dogfood.
**Owns:** `crates/matyan-engine/src/import.rs`, `tests/import.rs`, `tests/fixtures/tasks/`; `crates/matyan-cli/src/cmd/import.rs`; edits `crates/matyan-engine/src/read.rs`.
Needs only M1's engine; see `docs/plan.md` on pulling it forward.

## Handoff
Done in merge 1111a74: matyan import with idempotent re-import; demo/m5.sh imports this repo's tasks into a scratch project.
