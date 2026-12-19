---
id: T-0038
title: Engine change builder and write operations
status: done
milestone: M1
depends_on: [T-0026, T-0037]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
One write path for all of Matyan: refresh, build a change with a correct HLC and `seen` vector, validate it, write it atomically and ingest it, all under the write lock (format.md 5 and 6, D3). On top of it, the typed write operations clients call.

## Acceptance criteria
- [x] `write.rs`: `commit(actor, ops)` follows the write path of `docs/spec/runtime.md` step by step: checks without the lock, `write.lock` (`E_LOCKED` on timeout), refresh, the checks and guards against the current state (`E_STALE`), the HLC from `replicas` and the clock (format.md 5), `seen` (section 6), validation with the readers' validator (an invalid change is never written), the atomic write, ingest with `committed = 0`, release, then the `views` hook (a stub until T-0040). It runs the `rules::check` and `claims::augment` hooks on every draft (the latter a stub until T-0062) and returns the change ID and the op IDs.
- [x] `edit.rs`: `create` (ID from `ids.rs`, default status from settings, optional description, priority, type, labels, deps and links including `discovered_from`), `set`, `add`, `remove`, `describe` (base given by the caller, else the current head), `note`, `delete`, `config_set`, `ask`, `answer`, `resolve_raw`, `claim_raw`, `release_raw`. An edit with several ops is one change.
- [x] `ids.rs`: 5 characters of D15's alphabet from OS randomness, drawn again while the ID exists locally; the random source can be replaced in tests.
- [x] `rules.rs`: `check(draft, state, actor)`. M1 rules: ticket ops name an existing ticket (except `create`); values are valid. T-0066 adds the workflow rules here.
- [x] `actor.rs`: the human actor from `config.toml`, and an agent actor builder for MCP.
- [x] `crates/matyan-engine/tests/write.rs`: each operation writes exactly the expected ops (checked in the file's JSON); HLCs strictly increase over 1,000 writes with a clock that jumps backwards; `seen` holds the replicas section 6 requires and never the writer's own; a forced ID collision draws again; a failed write (read-only directory) leaves no file and an unchanged index; an invalid write is refused before anything touches the disk.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** engine-a. **Owns:** `crates/matyan-engine/src/actor.rs`, `src/ids.rs`, `src/write.rs`, `src/edit.rs`, `src/rules.rs`, `tests/write.rs`.
**Read:** `docs/spec/runtime.md` (write path); format.md 5, 6, 7, 9; D3, D15.

## Handoff
Done in merge d5f57c5 (engine and M1 CLI): 276 workspace tests pass; demo/m1.sh runs end to end in dir mode, and branch mode works through matyan-git.
