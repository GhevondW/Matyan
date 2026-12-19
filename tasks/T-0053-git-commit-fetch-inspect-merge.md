---
id: T-0053
title: Git plumbing commit, fetch and union merge
status: done
milestone: M3
depends_on: [T-0033, T-0052]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The git primitives under sync steps S2 to S4 of `docs/spec/runtime.md` (D20): build a commit of exactly the pending files with a private index, fetch into the tracking ref, and build the union merge, all without a worktree and without touching the user's `HEAD` or index.

## Acceptance criteria
- [x] `commit.rs`: the git side of P-commit: `read-tree` into the private index `GIT_INDEX_FILE=<lock dir>/data.index`, `ls-files -z`, `hash-object -w --no-filters --stdin-paths`, `update-index -z --add --index-info`, `write-tree`, `commit-tree`, and `update-ref` as compare-and-set, reporting "ref moved" separately so the caller can retry.
- [x] `fetch.rs`: the S3 fetch (explicit refspec into `refs/remotes/<r>/<b>`, `--no-write-fetch-head`, no tags, no submodules); on failure, `ls-remote --exit-code` to tell "no remote branch yet" from a failure, and stderr classified as `auth`, `offline` or `error` per runtime.md; a rewritten remote detected with `is-ancestor`.
- [x] `merge.rs`: the git side of P-merge: fast-forward detection, and the union tree (`read-tree H`, additions and non-op changes through `update-index`, deletions as zero-ID records), a two-parent `commit-tree`, compare-and-set `update-ref`.
- [x] `crates/matyan-git/tests/exchange.rs`, with local bare repos and an empty `GIT_CONFIG_GLOBAL`: only the given files are committed; the user's `HEAD`, index and `git status` stay unchanged; a moved ref is reported, not overwritten; fetch from a bare repo, from one whose branch doesn't exist yet, and from a missing path; the union of two divergent histories equals `git merge-tree --write-tree` where that git is available; unrelated histories; paths with spaces and non-ASCII names; 5,000 files in one commit (Windows command-line length); a SHA-256 repository.
- [x] `scripts/check.sh` passes on all three OSes.

## Notes
**Lane:** git-a. **Owns:** `crates/matyan-git/src/commit.rs`, `src/fetch.rs`, `src/merge.rs`, `tests/exchange.rs`.
Depends technically only on T-0033; it waits for the M2 checkpoint because milestones are gated (see `docs/plan.md` on pulling it forward). Validation of blobs is the engine's job (T-0055).
**Read:** `docs/spec/runtime.md` (the git layer, sync); D20.

## Handoff
Done in merge 39e0d91 (sync): Engine::sync per runtime.md 10 for branch and repo mode, status, sync before claim, doctor git checks; 32 tests with local bare remotes (three machines syncing concurrently); demo/m3.sh. CI green on Linux, macOS and Windows.
