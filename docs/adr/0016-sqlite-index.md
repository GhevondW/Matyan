---
id: ADR-0016
title: SQLite as the local, disposable index
status: accepted
date: 2026-12-20
tasks: [T-0005]
supersedes: []
superseded_by:
---
## Context
The brief: the SQLite index is a disposable cache that can always be rebuilt from the ops, and it is never committed. It must answer list, get, full-text search, ready work (`next`, with dependencies and priority), the inbox and conflicts. Without a daemon ([ADR-0003](0003-no-daemon-in-v1.md)), many processes read the index at once and writers update it under the write lock. Asked whether SQLite is needed, the human answered "no sql lite is ok" ([clarifications.md](../architecture/clarifications.md)). We read that as "SQLite is OK".

## Options
### A. SQLite through `rusqlite`, with SQLite bundled; WAL mode; FTS5 for search
Pros: mature; safe access from many processes; WAL lets readers run during writes; full-text search included; one file serves every process of a replica. Cons: C code in the build ([ADR-0001](0001-rust-and-toolchain.md)); cache invalidation must be right.

### B. No index: every process folds all changes in memory
Pros: no C dependency; nothing to invalidate. Cons: every MCP server holds the whole state and refolds at startup, a cost that grows with history; search must be written by hand; processes share no work.

### C. A pure-Rust embedded store (for example `redb`) plus our own search
Pros: no C compiler. Cons: access from many processes, queries and full-text search must be built by hand.

## Decision
A. Accepted by the human ("SQLite is OK", 2026-12-20).
- The index is `index.sqlite` in the state directory, in WAL mode. It is never committed.
- It is a cache: deleting it is always safe, and the next open rebuilds it from the change files.
- A `meta` table holds the schema version. On a mismatch the index is dropped and rebuilt.
- Writers ingest each new change and refold only the tickets it touches (tickets fold independently, format.md section 8), in one transaction under the write lock.
- Search uses FTS5 over titles, descriptions and notes.

**If the human meant "no SQLite", this reading is wrong** and the index design changes, most likely to option B.

## Consequences
- Easier: queries are SQL; every process sees the same state without IPC.
- Harder: WAL and locking need a local file system. A bug in ingest shows up as a stale cache; a rebuild fixes it, and tests compare the index with a fresh fold.
- Follow-up: confirm that the bundled SQLite build has FTS5 enabled; the schema; a rebuild command in `matyan doctor`.
