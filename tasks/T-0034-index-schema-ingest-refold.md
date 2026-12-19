---
id: T-0034
title: SQLite index schema, ingest and per-ticket refold
status: done
milestone: M1
depends_on: [T-0022]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The disposable SQLite cache of D16, with the schema and rules of `docs/spec/runtime.md`: ingest validated changes, refold only the tickets they touch, and answer the writer's questions (greatest HLC, `seen`) in time proportional to the number of replicas.

## Acceptance criteria
- [x] `schema.rs`: open or create `index.sqlite` with the pragmas of runtime.md; every table of its index section (`meta` with `schema_version`, `epoch` and `seq`; `changes` with the exact bytes, size, mtime and `committed`; `ops`, `replicas`, `tickets`, `ticket_sets`, `notes`, `conflicts`, `config`, `asks`, the FTS5 `search` table, `dirs`, `rejected`); the version rules (older: rebuild; newer: refuse to touch it); a clear error if FTS5 is missing.
- [x] `ingest.rs`: `ingest(changes)` in one transaction: insert changes and ops (duplicates ignored), update `replicas`, refold every ticket a new op names with `core::fold_ticket` over all its changes, refold the project state when a project op arrives, update `search` and `conflicts` (with the `seq` that first found each conflict), bump `seq`; all or nothing.
- [x] `refold.rs`: refold one ticket or everything; `last_hlc()` and `seen_vector(own_replica)` from `replicas`; known paths; mark changes committed.
- [x] `crates/matyan-index/tests/ingest.rs`: the state read back equals `core::fold` of the same changes; two batches in either order equal one batch; ingesting twice changes nothing; an older `schema_version` triggers a rebuild and a newer one is refused; a second connection reading during a write sees the old or the new state, never a mix; a failed transaction leaves the previous state; `seq` and `epoch` behave as runtime.md says.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** index. **Owns:** `crates/matyan-index/src/schema.rs`, `src/ingest.rs`, `src/refold.rs`, `tests/ingest.rs`.
**Dependencies:** `rusqlite` (bundled), `serde_json`.
Every SQLite write happens under `write.lock`, which the engine holds; the index crate doesn't take locks itself.
**Read:** format.md 6, 8; D16; `docs/spec/runtime.md` (the SQLite index).

## Handoff
Done in merge ef554d9 (matyan-index, 42 tests): schema per runtime.md section 7 with schema+fold versioning, ingest_and_refold, bounded seen vectors, list/ready/inbox/conflict queries, FTS5 search (bundled SQLite 3.55), rebuild, lease rules incl. LocalBounded.
