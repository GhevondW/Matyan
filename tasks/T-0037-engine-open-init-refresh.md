---
id: T-0037
title: Engine open, init and refresh
status: done
milestone: M1
depends_on: [T-0029, T-0031, T-0032, T-0033, T-0034]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The entry point every client uses (D3): find the project, check trust, set up the data location on first connection, open the state and the index, and refresh from the change files, failing closed on invalid data (format.md section 10, D9). Everything follows `docs/spec/runtime.md`.

## Acceptance criteria
- [x] `Engine::open(cwd, options)`: discover the manifest; resolve the location; in branch mode, the first-connection steps of runtime.md (branch from `B`, else from the tracking ref, else a new root commit; create the data dir; P-reconcile; `replica.json`; build the index); open the state dir and index; report trust (D17). `repo:` returns an error that names M3 (T-0056).
- [x] `Engine::init(...)` for `branch:` and `dir:` per runtime.md's first-connection section (manifest, `.matyan/.gitignore`, `.gitattributes`, trust, `config.toml` if missing); refuses if a manifest exists.
- [x] `reconcile.rs`: P-reconcile (runtime.md's plumbing procedures): materialize every op file of the data branch that the data dir lacks, validating each blob with its path; anything but an addition blocks the project with `E_INVALID_DATA`.
- [x] `refresh()`: the read path of runtime.md: the `dirs` mtime fast path with the racy rule; candidates read and validated under `write.lock`; invalid files recorded in `rejected` and the project blocked (`E_INVALID_DATA`, every file and reason listed) until they are gone or fixed; missing files block; stale temp files removed; a full listing at start and every 60 s in long-lived processes; a warning for changes more than 10 minutes ahead. It first calls the `viewedit` hook (a stub until T-0041).
- [x] `clock.rs`: a `Clock` trait, the system clock and a settable test clock; nothing else in the engine reads the time.
- [x] Shared fixture `crates/matyan-engine/tests/common/mod.rs`: temp Matyan home, temp project in `dir:` or `branch:` mode, test clock, human and agent actors.
- [x] `crates/matyan-engine/tests/open_init.rs`: init and reopen in both modes; opening from a subdirectory and from a second linked worktree of the code repo reaches the same state dir; a clone whose data branch exists on `origin` materializes its files on first open; an untrusted manifest is reported; an invalid file, an unknown `v` and a missing file each block the project, naming the file; files written by another process appear after `refresh`.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** engine. **Owns:** `crates/matyan-engine/src/clock.rs`, `src/open.rs`, `src/init.rs`, `src/reconcile.rs`, `src/refresh.rs`, `tests/open_init.rs`, `tests/common/mod.rs`.
`Engine` is defined in `open.rs`; other modules add `impl Engine` blocks. Sync (T-0055) reuses `reconcile.rs` without editing it.
**Read:** `docs/spec/runtime.md` (process model, local state, discovery, replica ID, read path, first connection, failure modes); format.md 2, 10; D3, D9, D10, D17.

## Handoff
Done in merge d5f57c5 (engine and M1 CLI): 276 workspace tests pass; demo/m1.sh runs end to end in dir mode, and branch mode works through matyan-git.
