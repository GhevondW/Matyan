---
id: T-0026
title: Project state, settings and query-time derivations
status: todo
milestone: M1
depends_on: [T-0022]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Project ops (format.md 8.8), the typed settings of section 9, and everything 8.9 derives at query time (claimed now, ready work, cycles, the inbox), as pure functions shared by the index and the engine.

## Acceptance criteria
- [ ] `fold/project.rs` implements `project::apply`: `config` last-writer-wins per key, asks by op ID, the last `answer` of each ask (8.8).
- [ ] `settings.rs`: typed settings with the defaults of section 9 (`statuses` with categories, `default_status`, `human_only`, `lease_s`, `sync_before_claim`, `context`). A status not in `statuses` has category `todo`. Values of the wrong type and unset tickets' statuses follow format.md, or `tools/refimpl/matyan_ref/query.py` where format.md is silent (recorded in the Handoff).
- [ ] `derived.rs`: `updated`; `claimed_now(ticket, now_ms)`; `ready(state, settings, actor, now_ms)` with the conditions and order of 8.9; `cycles(state)` with their conflict IDs; `inbox(state, settings)`.
- [ ] `crates/matyan-core/tests/project_derived.rs`: config overwrite and concurrent config; asks, answers and a second answer; default and custom statuses; ready work over a dependency chain, a deleted dependency, a missing dependency, a ticket claimed by another actor, one claimed by the caller, an expired lease; ordering by priority (including no priority) and then `created`; cycles of 2 and 3 tickets and a cycle broken by a delete; the inbox.
- [ ] The project-state cases in `docs/spec/testvectors/fold/` and every case in `docs/spec/testvectors/query/` pass in a direct test.
- [ ] `scripts/check.sh` passes.

## Notes
**Lane:** core-e. **Owns:** `crates/matyan-core/src/fold/project.rs`, `src/settings.rs`, `src/derived.rs`, `tests/project_derived.rs`.
**Read:** format.md 8.8, 8.9, 9; `tools/refimpl/matyan_ref/query.py`.

## Handoff
Not started.
