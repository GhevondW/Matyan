---
id: ADR-0020
title: Explicit sync through the git CLI, with plumbing merges and short locks
status: accepted
date: 2026-12-20
tasks: [T-0011]
supersedes: []
superseded_by:
---
## Context
The brief (section 4, Sync): explicit sync by default, as `matyan sync`, an MCP tool and a UI button. Its steps: commit the pending ops as one commit, fetch, merge (always clean), push, refold; if the push is rejected, fetch and retry. Network operations shell out to `git`, so the user's keys and credential helpers just work. Status is always visible. Requirement R2 adds the validity gate ([ADR-0009](0009-validity-gate.md)). Without a daemon, other processes keep writing while a sync runs ([ADR-0003](0003-no-daemon-in-v1.md)), and the data branch is never checked out ([ADR-0011](0011-local-state-layout.md)).

## Options
### Network access
- **A. The `git` CLI.** Pros: the user's config, keys, credential helpers and proxies work unchanged; required by the brief. Cons: one process per command; output must be parsed.
- **B. A git library (`git2`, `gix`).** Cons: authentication behaves differently from the user's `git`; a second path to debug.

### Integrating remote changes
- **A. `git merge` or `git pull`.** Cons: needs a checked-out worktree, which ADR-0011 rules out; runs the user's hooks; can leave `MERGE_HEAD` behind.
- **B. Rebase local commits onto the remote.** Cons: rewrites commits; needs a worktree too; no gain, since add-only merges are always clean.
- **C. A union merge built with plumbing.** The tree is ours plus every gated addition; the commit has two parents. Pros: no worktree, no hooks; a compare-and-set `update-ref` keeps it safe against concurrent writers. The lab showed it equals `git merge-tree --write-tree` (runtime.md section 9.4).

### Locking
- **A. Hold the write lock for the whole sync.** Cons: a slow network stalls every local writer.
- **B. `sync.lock` for the whole sync, `write.lock` only for the local steps.** Pros: one sync at a time per data dir; agents keep writing during fetch and push.

## Decision
A, C and B. The procedure is specified step by step in [runtime.md](../spec/runtime.md) section 10:
- **S0.** Take `sync.lock`; check git (2.31 or later); resolve the remote and branch. Refuse if the data branch is checked out in some worktree.
- **S1–S2.** Ingest view edits. Under `write.lock`: a stat sweep of committed files, a refresh, then **P-commit**: the pending files go into a private index, `commit-tree`, and a compare-and-set `update-ref`. Release the lock.
- **S3.** Fetch by ref name with no lock held: `git fetch --no-tags --no-write-fetch-head <r> +refs/heads/<b>:refs/remotes/<r>/<b>`. A missing remote branch means the push will create it.
- **S4.** Under `write.lock`: the gate judges the incoming commit against **every merge base** from `git merge-base --all` (the empty tree for unrelated histories); then the union merge, a compare-and-set `update-ref`, writing the new files into the data dir, and ingest. A failed gate stops the sync without pushing.
- **S5.** Push with no lock held: `git push --porcelain --no-verify --no-signed <r> <sha>:refs/heads/<b>`. On "fetch first" or "non-fast-forward", back off and return to S3, at most 5 times. On success, update the tracking ref.
- **S6.** Regenerate views, release `sync.lock`, return a machine-readable report.

The refold moves from the brief's last step into S4, so local readers see remote changes even if the push fails. With no remote, sync only commits; dir mode has no sync. Status (pending, unpushed, incoming, ahead/behind, last fetch) is computed locally, without the network (runtime.md section 11).

Decided by Claude under the human's fast-track delegation (2026-12-20), and accepted by the human on 2026-12-20 ("approve nex steps continue"; [clarifications.md](../architecture/clarifications.md)).

## Consequences
- Easier: Matyan never runs `git merge` and never uses a worktree index, so a crash can't leave a half-done merge; the next sync finishes what a crashed one began (runtime.md section 16). Two syncs can't interleave.
- Without a terminal (MCP, TUI), git runs non-interactively and fails instead of prompting. Network commands time out after 120 s, and the whole child process tree is killed. Beads once held its lock for almost nine hours behind a stuck `ssh` ([prior-art.md](../architecture/prior-art.md), finding F7).
- "Pushed" is reported only from git's porcelain output for the exact ref ([prior-art.md](../architecture/prior-art.md), "Avoid" item 11).
- A rewritten remote is detected and warned about. The union merge puts back files the rewrite dropped, and a rewrite that commits deletions is refused by the gate.
- Follow-up: sync tests with local bare repos that simulate several machines, including rejected pushes, unrelated histories and a rewritten remote.
