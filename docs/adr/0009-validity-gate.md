---
id: ADR-0009
title: A validity gate that fails closed on any invalid change file
status: proposed
date: 2026-12-20
tasks: [T-0011]
supersedes: []
superseded_by:
---
## Context
Requirement R2 ([clarifications.md](../architecture/clarifications.md)): always commit and push a valid state; if the data is invalid or has been changed, report it and do not open it. Invalid means a change file that is malformed, modified, misnamed, misplaced, or of an unknown format version (format.md section 4.3). T-0011 asks to compare failing closed for the whole project with setting the bad files aside and opening the rest read-only.

## Options
### A. Fail closed for the whole project
Pros: never computes a state from part of the data; matches R2 literally; one simple rule. Cons: one bad file blocks all work on that project until it is fixed.

### B. Quarantine bad files, open the rest read-only
Pros: the user can still read tickets. Cons: the state shown is a fold over a subset and may differ from every other replica's; agents may act on it; a read-only mode is extra code and extra states.

### C. Quarantine bad files, open the rest read-write
Cons: new changes would carry a `seen` vector and decisions based on partial data. Unsafe.

## Decision
A, at four checkpoints (format.md section 10):
1. **Before writing** a change, the engine validates the bytes and the path it is about to write.
2. **Before commit and push**, sync validates every pending file and commits exactly those.
3. **Before merging incoming data**, sync inspects `git diff --name-status HEAD...FETCH_HEAD`. It merges only if every entry is the addition of a valid change file at `<project-dir>/ops/<YYYY-MM>/<name>.json`, for any project directory in the data repo. Anything else (a modification, deletion or rename anywhere, or any other added file) means no merge. Local data is untouched, and every bad path is reported with its reason. If there is no merge base (the remote history was replaced), there is no merge either. An incoming change with a `v` this client does not support also stops the merge, with the message "upgrade Matyan to sync"; the local project stays open ([ADR-0014](0014-format-versioning.md)).
4. **At open**, every file under `ops/` must be valid and have a supported `v`, or the project is not opened, for reading or for writing. Dotfiles, the temporary files of an interrupted write, are not changes and are ignored.

`matyan doctor` lists each bad file and why, and prints how to recover. A modified committed file can be restored from git. A bad remote must be fixed on the remote, for example by reverting the bad commit.

Decided by Claude under the human's fast-track delegation (2026-12-20); implementation proceeds on this basis; the human may veto.

## Consequences
- Easier: one rule and no partial states. A bad remote never touches local data. Local work continues, and sync reports the gate failure until the remote is fixed.
- Harder: one bad file blocks the project on that machine. A careless hand edit inside the data worktree is enough.
- Checkpoint 3 is stricter than format.md section 10, which only forbids modifying, renaming or deleting files under `ops/`. Here, paths outside `ops/` are refused too: a README edited in a data repo, or a reserved `snapshots/` directory written by a later version (format.md section 3). The two texts must be aligned; this is listed as unresolved.
- Cost: checkpoint 4 hashes every change file, so it grows with history. Incremental validation (the index remembers which files it validated; `git status` reports modified committed files) is follow-up work for `docs/spec/runtime.md`.
- Follow-up: sync tests with a remote that adds an invalid file, modifies a file, deletes a file, and is rewritten.
