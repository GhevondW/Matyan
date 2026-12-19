---
id: ADR-0011
title: Local state layout, with hidden data and shared state per repo
status: proposed
date: 2026-12-20
tasks: [T-0009]
supersedes: []
superseded_by:
---
## Context
Each replica needs local state that is never committed: the index, the write lock, the replica ID, the last fetch time, and, in branch mode, the files of the data branch on disk. The brief wants the data branch out of sight, so ticket commits never show up in code history, PRs, `git status` or IDE indexing. Open question 9: agents in separate git worktrees of one code repo must find the same project and coordinate.

Beads ran almost this layout (a data branch in a hidden worktree under `.git/`) and hit three kinds of bugs: a branch stuck as "already checked out", one data worktree per worktree in bare repos, and config leaking into the user's worktree. It later dropped the layout ([prior-art.md](../architecture/prior-art.md), finding F4 and "Avoid" item 6).

## Options
### Where the state lives
- **A. Inside each code worktree (`.matyan/state/`).** Cons: each worktree gets its own index, lock and replica. Agents in sibling worktrees would not share a lock; their writes would be concurrent, and they would conflict with each other.
- **B. In the repo's common git directory.** Every worktree of a repo has the same `git rev-parse --git-common-dir`. Pros: one data directory, one index, one lock and one replica for the whole repo; hidden inside `.git`. Cons: tied to git; deleting `.git` deletes the state, which is correct.
- **C. All under `~/.matyan/`, keyed by repo path.** Pros: one place to look. Cons: moving or deleting a repo leaves orphaned state; two paths to one repo (symlinks) give two replicas.

### How the data branch reaches the disk (branch mode)
- **A. A registered `git worktree` of the orphan branch.** Pros: plain git commands work in it. Cons: it shows in `git worktree list`; the branch counts as checked out; Beads' bugs above.
- **B. Plumbing with a private index.** Git runs with `GIT_DIR=<git-common-dir>`, `GIT_WORK_TREE=<git-common-dir>/matyan/data` and a private `GIT_INDEX_FILE`, and the branch ref moves with `commit-tree` and `update-ref`. Pros: nothing is registered and no branch is ever checked out. Cons: more git plumbing to get right; not yet tested in a spike.

## Decision
B for where the state lives. **The data directory is `<git-common-dir>/matyan/data/`, never inside the user's checkout.** The exact mechanism for branch mode (a registered worktree or plumbing with a private index) follows `docs/spec/runtime.md`, which is evaluating finding F4.

Layout:
- **Global:** `~/.matyan/` (or `MATYAN_HOME`) holds `config.toml` (machine name, human name) and `trusted.toml`.
- **Branch mode:** data at `<git-common-dir>/matyan/data/`; state at `<git-common-dir>/matyan/state/`. The orphan branch is created with plumbing (an empty tree, `git commit-tree`, `git update-ref`), so the user's checkout is never touched. On a fresh clone, the local branch starts from `origin/<branch>` if that exists, and empty otherwise.
- **Repo mode:** the clone is `~/.matyan/repos/<12 hex of SHA-256(url)>/clone/`; the state is `~/.matyan/repos/<same>/state/<project>/`.
- **Dir mode:** the state is `<manifest dir>/.matyan/state/`.
- **State directory:** `index.sqlite` with its WAL, `write.lock`, `replica.json` (the ID and the absolute path of the state directory), `last_fetch`.
- **Views:** `<manifest dir>/.matyan/views/`, one set per worktree. `.matyan/.gitignore` contains `*` ([ADR-0012](0012-generated-views.md)).

Decided by Claude under the human's fast-track delegation (2026-12-20); implementation proceeds on this basis; the human may veto.

## Consequences
- Easier: open question 9 needs no discovery protocol; any worktree resolves the same state.
- The data branch is still a normal branch: `git branch` lists it and `git push --all` pushes it. That is visible but harmless.
- In repo mode, several projects share one clone but have separate state, locks and replicas. Git commands on the shared clone need a lock of their own; this is listed as unresolved.
- One data repo reached through two URL spellings (SSH and HTTPS) gets two clones and two replicas. That is correct but wasteful.
- Follow-up: tests in a bare repo with several worktrees, and in a repo with `core.sparseCheckout` set; `matyan init` and first-open code paths for each mode.
