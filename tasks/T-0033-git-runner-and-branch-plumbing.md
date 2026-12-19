---
id: T-0033
title: Git runner and data-branch plumbing for branch mode
status: done
milestone: M1
depends_on: [T-0017]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The local half of `matyan-git`: run the `git` CLI exactly as `docs/spec/runtime.md` prescribes, and the plumbing that branch mode needs on one machine. Matyan never checks out the data branch: it creates the branch with plumbing and reads commits and blobs directly, without touching the user's `HEAD`, index or any worktree. Network operations come in M3.

## Acceptance criteria
- [x] `run.rs`: every invocation as runtime.md's "how git is run" rules say: `--git-dir`, the safe `-c` config (hooks path, line endings, signing, color), cleaned environment (`git rev-parse --local-env-vars`), `LC_ALL=C`, null stdin, the non-interactive mode, timeouts that kill the child's whole process tree, the identity fallback, the minimum git version check, and object IDs of 40 or 64 hex characters.
- [x] `repo.rs`: absolute git common dir, show-toplevel, `rev-parse --verify`, `merge-base --all`, `merge-base --is-ancestor`, and `worktree list --porcelain` (to detect a checked-out data branch).
- [x] `orphan.rs`: create the data branch for `matyan init` and for a fresh clone as runtime.md's first-connection section says: from `refs/remotes/<r>/<b>` when it exists, else a root commit holding `.gitattributes` with `* -text`; `update-ref` as compare-and-set (create-only).
- [x] `inspect.rs`: `diff --raw -z --no-renames --no-abbrev` between two commits or trees, parsed into status, modes, object IDs and paths; a `cat-file --batch` reader that streams many blobs through one process. Used by P-reconcile (T-0037) and by the gate (T-0055).
- [x] `crates/matyan-git/tests/local.rs`, with temp repos and `GIT_CONFIG_GLOBAL` pointed at an empty file: creating the data branch leaves `git status --porcelain`, `HEAD`, the index and every worktree unchanged; a `reference-transaction` hook and a `post-commit` hook that fail have no effect; works in a SHA-256 repository (`git init --object-format=sha256`); works with `GIT_DIR` and `GIT_INDEX_FILE` set to wrong values in the parent environment; works with no `user.name`; a hanging fake git command is killed at its timeout; `inspect` reads 1,000 blobs through one process.
- [x] `scripts/check.sh` passes on all three OSes.

## Notes
**Lane:** git. **Owns:** `crates/matyan-git/src/run.rs`, `src/repo.rs`, `src/orphan.rs`, `src/inspect.rs`, `tests/local.rs`.
**Dependencies:** std only; dev `tempfile`. `matyan-git` doesn't depend on `matyan-core`: it returns bytes and paths, and the engine validates them.
**Read:** `docs/spec/runtime.md` (the git layer, first connection); D19. runtime.md replaces D11's hidden worktree.

## Handoff
Done in merge 4200237 (matyan-git, 67 tests on SHA-1 and SHA-256).
