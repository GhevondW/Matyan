---
id: T-0056
title: Repo mode and pointer manifests
status: done
milestone: M3
depends_on: [T-0054]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The second data location of the brief (section 4): a separate data repo holding many projects, reached from a code repo through a pointer manifest (`repo:<url>#<path>`, D10), with the bare clone, data dir and lock dir of `docs/spec/runtime.md`.

## Acceptance criteria
- [x] `repo_mode.rs`: the repo-mode first connection of runtime.md (`$MATYAN_HOME/repos/<h>/` with its `write.lock`, the bare clone through `clone.rs`, the project's `.gitattributes` commit when `<p>/` is new, P-reconcile into `data/`, `state/<project>/`); opening on a new machine without writing a manifest; one data dir and lock dir shared by every project of that data repo; two code repos pointing at the same project share one state dir and replica.
- [x] `open.rs` dispatches `repo:` to it instead of returning an error.
- [x] The sync of T-0055 covers every project of the data repo; this is tested across machines in T-0058.
- [x] `crates/matyan-engine/tests/repo_mode.rs`: a pointer manifest in a code repo opens a project in a local data repo; two projects in one data repo; two code repos sharing one project; an unreachable remote on first open fails with git's message; `MATYAN_HOME` isolates everything.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** sync-b. **Owns:** `crates/matyan-engine/src/repo_mode.rs`, `tests/repo_mode.rs`; edits `src/open.rs` (T-0037's, done by then).
**Read:** `docs/spec/runtime.md` (local state, first connection); D10.

## Handoff
Done in merge 39e0d91 (sync): Engine::sync per runtime.md 10 for branch and repo mode, status, sync before claim, doctor git checks; 32 tests with local bare remotes (three machines syncing concurrently); demo/m3.sh. CI green on Linux, macOS and Windows.
