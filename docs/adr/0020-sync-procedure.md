---
id: ADR-0020
title: Explicit sync through the git CLI, with the lock held only for local steps
status: proposed
date: 2026-12-20
tasks: [T-0011]
supersedes: []
superseded_by:
---
## Context
The brief (section 4, Sync): explicit sync by default, as `matyan sync`, an MCP tool and a UI button. Its steps: commit the pending ops as one commit, fetch, merge (always clean), push, refold; if the push is rejected, fetch and retry. Network operations shell out to `git`, so the user's SSH keys and credential helpers just work. Status is always visible: local ops not yet pushed, remote changes available, last fetch time. Requirement R2 adds the validity gate ([ADR-0009](0009-validity-gate.md)). Without a daemon, other processes keep writing while a sync runs ([ADR-0003](0003-no-daemon-in-v1.md)).

## Options
### Network access
- **A. The `git` CLI.** Pros: the user's config, keys, credential helpers and proxies work unchanged; required by the brief. Cons: one process per command; output must be parsed.
- **B. A git library (`git2`, `gix`).** Cons: authentication behaves differently from the user's `git`; a second path to debug.

### Integrating remote changes
- **A. Merge `FETCH_HEAD`, fast-forward when possible.** Pros: one command; never rewrites a commit; the gate inspects one diff. Cons: merge commits in the data history.
- **B. Rebase local commits onto the remote.** Pros: linear history. Cons: rewrites commits; more steps to recover after a crash; no gain, since add-only merges are always clean.

### Locking
- **A. Hold the write lock for the whole sync.** Cons: a slow network stalls every local writer.
- **B. Hold it only for the local steps (commit; gate, merge and ingest).** Pros: agents keep writing during fetch and push.

## Decision
The `git` CLI, merge, and the lock held only for the local steps. The procedure, specified step by step in [runtime.md](../spec/runtime.md):
1. Take the write lock. Validate the pending (uncommitted) change files, `git add` exactly those, and commit "matyan: N changes". Release the lock.
2. `git fetch <remote> <branch>`.
3. Take the lock. Check the incoming diff with the gate. If it passes, merge `FETCH_HEAD`, ingest the new files and refold the affected tickets. Release the lock.
4. `git push <remote> HEAD:<branch>`. If it is rejected as non-fast-forward, go back to step 2, at most 5 times.
5. Report how many changes were pushed and received, and any new conflicts.

The refold moves from the brief's last step into step 3, so local readers see remote changes even if the push fails. With no remote configured, sync only commits. Dir mode has no sync.

Status, all local and cheap: pending = uncommitted change files; ahead/behind = `git rev-list --left-right --count HEAD...<remote>/<branch>`, as of the last fetch; the last fetch time, stored in the state directory.

Decided by Claude under the human's fast-track delegation (2026-12-20); implementation proceeds on this basis; the human may veto.

## Consequences
- Easier: every step is a plain git command that a human can repeat by hand; a crash at any step leaves a state that the next sync continues from.
- Two syncs must not interleave (for example, two agents calling `sync` at once), and in repo mode several projects share one clone. Both need a lock around git commands, which `runtime.md` must define. Listed as unresolved.
- Git must never wait for a password when no terminal is attached, as in the MCP server. There sync runs git non-interactively and reports an authentication failure instead. Git child processes are killed on timeout, and the write lock is never held while they run: Beads once held its lock for almost nine hours behind a stuck `ssh` ([prior-art.md](../architecture/prior-art.md), finding F7).
- "Pushed" is reported only after the remote ref is checked, and the result is machine-readable for the CLI and MCP ([prior-art.md](../architecture/prior-art.md), "Avoid" item 11 and "Copy" item 10).
- Follow-up: sync tests with local bare repos that simulate several machines, including rejected pushes and a rewritten remote.
