---
id: ADR-0011
title: Local state layout; branch-mode data is written through git plumbing, never checked out
status: accepted
date: 2026-12-20
tasks: [T-0009]
supersedes: []
superseded_by:
---
## Context
Each replica needs local state that is never committed: the index, the locks, the replica ID, the last fetch time, and the files of the data branch on disk. The brief wants the data branch out of sight, so ticket commits never show up in code history, PRs, `git status` or IDE indexing. Open question 9: agents in separate git worktrees of one code repo must find the same project and coordinate. Beads ran almost the design below as option A, a data branch in a hidden worktree under `.git/`, hit many bugs with it, and later dropped it ([prior-art.md](../architecture/prior-art.md), finding F4).

## Options
### Where the state lives
- **A. Inside each code worktree (`.matyan/state/`).** Cons: each worktree gets its own index, lock and replica, so agents in sibling worktrees would conflict with each other.
- **B. In the repo's common git directory `<G>`** (`git rev-parse --path-format=absolute --git-common-dir`, the same in every worktree). Pros: one data dir, one index, one lock and one replica for the whole repo; hidden inside `.git`.
- **C. All under `~/.matyan/`, keyed by repo path.** Cons: moving or deleting a repo orphans the state; two paths to one repo give two replicas.

### How the data branch reaches the disk (branch mode)
- **A. A registered `git worktree` of the data branch.** In the lab ([runtime.md](../spec/runtime.md) sections 9.1 and 18) it failed six ways: a `cp -R` of the repo left the copy's data worktree pointing at the original repo, so the copy would commit into the original; the user's hooks ran on Matyan's operations; `core.autocrlf=true` rewrote change files with CRLF, which makes them invalid; a global excludes file hid change files from `git add`; a deleted worktree directory made `git worktree add` fail until a prune; and the branch could no longer be checked out anywhere else.
- **B. A registered worktree with `--relative-paths` (git 2.48).** Fixes the copy problem only. Rejected: it sets `core.repositoryformatversion=1` and `extensions.relativeWorktrees` in the user's repo, which older git, libgit2 and JGit tools refuse.
- **C. Plumbing with a private index.** The data dir is a plain directory that Matyan writes itself. Commits and merges use `GIT_INDEX_FILE=<lock dir>/data.index`, `commit-tree`, and a compare-and-set `update-ref`. Pros: no worktree, no `.git` pointer file, no checkout, so none of A's failures can happen; files are written atomically with exact bytes. Cons: about 150 lines of plumbing in `matyan-git`; users browse the data with `git log` and `git show` instead of `cd`.

## Decision
B for where the state lives, and C for branch mode. **Matyan never checks out the data branch and never touches the user's `HEAD`, index or worktrees.** Every git command runs with hooks disabled and line-ending conversion off (runtime.md section 9.2). Minimum git version: 2.31, for `--path-format=absolute`. v1 supports one data branch per repository.

Layout (runtime.md section 2). The *lock dir* holds the locks of one data dir; the *state dir* holds one project's index and replica ID.

| Mode | Git dir | Data dir | Lock dir | State dir |
|---|---|---|---|---|
| `branch:<b>` | `<G>` | `<G>/matyan/data/` | `<G>/matyan/state/` | `<G>/matyan/state/` |
| `repo:<url>#<p>` | `$MATYAN_HOME/repos/<h>/git/` (bare clone) | `$MATYAN_HOME/repos/<h>/data/` | `$MATYAN_HOME/repos/<h>/` | `$MATYAN_HOME/repos/<h>/state/<project>/` |
| `dir:<p>` | none | `<manifest dir>/<p>/` | `<manifest dir>/.matyan/state/` | `<manifest dir>/.matyan/state/` |

- The lock dir holds `write.lock`, `sync.lock`, their `.owner` records, `data.index`, `materialized` and `last_fetch`. The state dir holds `index.sqlite` and `replica.json`.
- Global: `$MATYAN_HOME` (default `~/.matyan`) holds `config.toml`, `trusted.toml`, `repos/` and `logs/`. Views: `<manifest dir>/.matyan/views/`, one set per worktree ([ADR-0012](0012-generated-views.md)).

Decided by Claude under the human's fast-track delegation (2026-12-20), and accepted by the human on 2026-12-20 ("approve nex steps continue"; [clarifications.md](../architecture/clarifications.md)).

## Consequences
- Easier: open question 9 needs no discovery protocol. Copies, bare repos, hooks and `core.autocrlf` can't break the data. The data branch stays free to be checked out, though sync refuses to run while it is.
- Harder: Matyan owns the plumbing (P-commit, P-reconcile, P-merge in runtime.md section 9.4) and must accept both SHA-1 and SHA-256 repos.
- In repo mode, one lock dir and one data dir serve every project of a data repo on this machine, so one sync covers all of them.
- Follow-up: keep the lab cases of runtime.md section 18 as integration tests.
