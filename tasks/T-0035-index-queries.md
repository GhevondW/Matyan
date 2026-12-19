---
id: T-0035
title: Index queries for list, get, next, inbox and conflicts
status: in_progress
milestone: M1
depends_on: [T-0026, T-0034]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The read queries every client needs, on top of the index, using the pure derivations of `matyan-core` so that the index and the reference agree.

## Acceptance criteria
- [ ] `query.rs`: `list(filter)` by status, category, label, assignee, claim holder and deleted, with sort, limit and offset; `get(id)` with notes and conflicts; `next(actor, now_ms, limit)` through `core::derived::ready`; `conflicts(filter)` including derived cycles; `inbox()`; `unanswered_asks()`; `resolve_id(text)` for unique ID prefixes and aliases, or an error listing the candidates.
- [ ] Results are plain Rust types; no SQL types in the API.
- [ ] `crates/matyan-index/tests/query.rs`: each filter; `next` over a dependency chain, a deleted dependency, claims by another actor and by the caller, an expired lease; the inbox mix; a cycle listed as a conflict; ambiguous and unknown prefixes; an `#[ignore]` test lists 10,000 tickets (time in the Handoff).
- [ ] `scripts/check.sh` passes.

## Notes
**Lane:** index-a. **Owns:** `crates/matyan-index/src/query.rs`, `tests/query.rs`.
**Read:** format.md 8.9, 9.

## Handoff
In progress: matyan-index agent.
