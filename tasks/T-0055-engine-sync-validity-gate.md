---
id: T-0055
title: Engine sync procedure with the validity gate
status: done
milestone: M3
depends_on: [T-0053, T-0054]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
`sync` exactly as D20 and the sync section of `docs/spec/runtime.md` describe it (steps S0 to S6), with the validity gate of format.md section 10 and D9 (requirement R2): never commit or push an invalid change, never merge invalid incoming data, and leave local data untouched when refusing.

## Acceptance criteria
- [x] `sync.rs`: S0 (`sync.lock`, git version, remote and branch, refuse if the data branch is checked out in a worktree), S1 (view edits), S2 (stat sweep, refresh, P-commit, under `write.lock`), S3 (fetch without locks), S4 (P-gate and P-merge under `write.lock`, then P-reconcile and ingest; new conflicts and claim changes recorded; the duplicate-replica check), S5 (push, retried with backoff and jitter up to `push_retries`), S6 (views, report). The report has the fields runtime.md lists.
- [x] P-gate: merge bases with `--all` (empty tree for unrelated histories), one diff per base, only additions of regular files on op paths, every added blob validated with its path; anything else rejects the whole merge with every path and reason, `E_REMOTE_INVALID`, a record for the `sync_refused` notice, and no push. An unsupported `v` says to upgrade Matyan and leaves the local project open (format.md 11).
- [x] P-commit validates every pending file; an invalid one of this project aborts with `E_INVALID_DATA`, one of another project in the same data dir is left out and reported.
- [x] No remote: commit only. `dir:` projects: a clear "no sync" result. Network and authentication failures keep the local commit and report `E_SYNC`.
- [x] A crash between any two steps leaves a state that the next sync completes (tested with a failure injected between steps through a test-only hook).
- [x] `crates/matyan-engine/tests/common/machines.rs`: a fixture with a bare remote and N machines, each with its own Matyan home, code clone and test clock; later tests include it with `#[path]`.
- [x] `crates/matyan-engine/tests/sync.rs`: two machines exchange changes in `branch:` mode; a push race recovers by retrying; incoming modified, deleted and symlinked op files are refused with local files and index unchanged and every path named; an incoming unknown `v`; after the bad file is removed upstream, the next sync merges; a rewritten remote gives the warning and loses nothing; the code branch and the user's index never change.
- [x] `scripts/check.sh` passes on all three OSes.

## Notes
**Lane:** sync-a. **Owns:** `crates/matyan-engine/src/sync.rs`, `tests/sync.rs`, `tests/common/machines.rs`.
Uses P-reconcile from `reconcile.rs` (T-0037) without editing it.
**Read:** `docs/spec/runtime.md` (the git layer, sync, crash safety, failure modes); format.md 10, 11; D9, D20.

## Handoff
Done in merge 39e0d91 (sync): Engine::sync per runtime.md 10 for branch and repo mode, status, sync before claim, doctor git checks; 32 tests with local bare remotes (three machines syncing concurrently); demo/m3.sh. CI green on Linux, macOS and Windows.
