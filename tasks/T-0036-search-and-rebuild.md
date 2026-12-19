---
id: T-0036
title: Full-text search and index rebuild
status: done
milestone: M1
depends_on: [T-0034]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Full-text search for `matyan search` and the MCP `search` tool, and a rebuild of the index from the change files (D16: the index is always rebuildable).

## Acceptance criteria
- [x] `search.rs`: search over title, description and notes with bm25 ranking (title weighted higher), a short snippet, and the filters of `list`. Plain words are ANDed, double quotes make a phrase, and FTS5 syntax in user input is escaped so no input causes an SQL error.
- [x] `rebuild.rs`: drop and rebuild from an iterator of changes with a progress callback; used after a schema change and by `matyan doctor --rebuild` (T-0057).
- [x] `crates/matyan-index/tests/search.rs`: hits in title, description and notes; title hits rank first; punctuation, quotes and FTS operators (`AND`, `*`, `-`, `:`) in queries; non-ASCII words and diacritics; deleted tickets hidden by default; a rebuilt index answers every query like the incrementally built one.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** index-b. **Owns:** `crates/matyan-index/src/search.rs`, `src/rebuild.rs`, `tests/search.rs`.
**Read:** D16; the `search` command in `docs/spec/cli.md` and the `search` tool in `docs/spec/mcp.md`.

## Handoff
Done in merge ef554d9 (matyan-index, 42 tests): schema per runtime.md section 7 with schema+fold versioning, ingest_and_refold, bounded seen vectors, list/ready/inbox/conflict queries, FTS5 search (bundled SQLite 3.55), rebuild, lease rules incl. LocalBounded.
