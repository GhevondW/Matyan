---
id: ADR-0009
title: A validity gate that fails closed on any invalid change file
status: accepted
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
A, at four checkpoints (format.md section 10; procedures in [runtime.md](../spec/runtime.md) sections 6, 9.4 and 10):
1. **Before writing** a change, the engine validates the bytes and the path it is about to write.
2. **Before commit and push**, sync validates every pending file and commits exactly those.
3. **Before merging incoming data**, the gate (P-gate) diffs the incoming commit against every merge base from `git merge-base --all`, and reads every added blob from git before anything reaches the data dir. The merge is allowed only if every change to an op path (a path with an `ops` segment) is the addition of a valid change file at `<project-dir>/ops/<YYYY-MM>/<name>.json`, for any project directory in the data repo. A modification, rename or deletion of an op path, or any other file under `ops`, rejects the whole merge, and every bad path is reported with its reason. Other paths (a README the data repo was created with, a project's `.gitattributes`) are not validated, are kept in the merge so a push never deletes them from the remote, and are never read or materialized. **Unrelated histories are allowed** under the same rule, with the empty tree as the base: two replicas that each started the project before their first sync must still merge. An incoming change with an unsupported `v` also rejects the merge, with "upgrade Matyan"; the local project stays open ([ADR-0014](0014-format-versioning.md)).
4. **At open and on every refresh**, every file under `ops/` must be valid and have a supported `v`, or the project is blocked for reading and for writing. Dotfiles, the temporary files of an interrupted write, are not changes and are ignored.

`matyan doctor` lists each bad file and why. `doctor --fix` restores committed files from git and pending files from the bytes kept in the index. A bad remote must be fixed on the remote with a normal commit; the gate judges the net diff, so a bad file that is later deleted there never arrives.

Decided by Claude under the human's fast-track delegation (2026-12-20), and accepted by the human on 2026-12-20 ("approve nex steps continue"; [clarifications.md](../architecture/clarifications.md)).

## Consequences
- Easier: one rule and no partial states. A bad remote never touches local data. Local work continues, and sync reports the gate failure until the remote is fixed.
- Harder: one bad file blocks the project on that machine. A careless hand edit inside the data dir is enough. Non-op files in a data repo, such as a README, can't be edited on the remote without stopping every sync.
- Reserved names such as `snapshots/` are refused by version 1, so a later version that adds them must also raise `v` (format.md section 3).
- Cost: checking stays cheap. A refresh validates only new files, sync's stat sweep compares size and mtime of committed files, and `doctor` and index rebuilds verify every byte (runtime.md sections 6 and 10).
- Follow-up: sync tests with a remote that adds an invalid file, modifies a file, deletes a file, adds a non-op file, has several merge bases, and has an unrelated history.
