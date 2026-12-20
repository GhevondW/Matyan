---
id: ADR-0006
title: Causality through per-change seen vectors and per-replica IDs
status: accepted
date: 2026-12-20
tasks: [T-0007]
supersedes: []
superseded_by:
---
## Context
Several merge rules need to know whether one write saw another:
- Conflict review (requirement R1 in [clarifications.md](../architecture/clarifications.md)) must tell a concurrent overwrite from an informed one.
- Add-wins sets need "this remove observed that add".
- An edit against a delete, a claim takeover and a forced release all depend on what the writer had seen.

The answer must be exact, the same on every replica, and small enough to store in every change. Replicas can be many and short-lived: CI runs, agent containers and fresh clones each make one ([prior-art.md](../architecture/prior-art.md), finding F6).

## Options
### A. Per-field `prev` pointers
Each `set` names the op it replaces. Pros: precise and small for scalar fields. Cons: cannot express what a remove observed per set element, an edit against a delete, or a takeover; each rule would need its own mechanism.

### B. Full version vectors keyed by actor
Pros: the textbook answer. Cons: an actor is an agent session, so the vector grows with every session, hundreds a month.

### C. Git commit ancestry, or hashes of the frontier changes (git-bug, Radicle, Automerge)
Pros: size tracks the number of concurrent heads, not the number of writers. Cons: pending changes are not commits yet, and one commit holds many changes, so git ancestry would make the fold depend on git history instead of the set of files. Frontier hashes per change would work, but every causality check then walks a graph instead of comparing two HLCs.

### D. A full `seen` map per change: for each other replica present, its greatest HLC
Pros: one simple test for every rule. Cons: every change carries every replica that ever wrote, forever.

### E. A bounded `seen` map: only the replicas that wrote to the tickets this change touches
Pros: the same simple test as D; stays small with many short-lived replicas. Cons: a writer must know, per ticket, which replicas wrote to it (the index has that).

## Decision
E, as specified in format.md section 6. `seen[R]` is the greatest HLC among replica R's changes present in the writing replica. The map MUST contain every other replica that has, in the writing replica, at least one change with an op on a ticket this change touches; it MAY contain more. Every causality check in the fold compares two changes that touch the same ticket, so the bounded map is exact for the fold.

It is exact because each replica writes one change at a time in HLC order, and sync moves whole git histories. So every replica holds an HLC-ordered prefix of every other replica's changes, and one HLC per replica says exactly what a writer had.

A replica is one local state directory. `replica.json` stores the replica ID and the absolute path of the state directory. If the stored path differs from the actual one, the repo was copied or moved, and a new ID is generated. That keeps a copy from writing as a second replica with the same ID.

Decided by Claude under the human's fast-track delegation (2026-12-20), and accepted by the human on 2026-12-20 ("approve nex steps continue"; [clarifications.md](../architecture/clarifications.md)).

## Consequences
- Easier: one causality test (format.md section 6) serves every rule in section 8. The map's size depends on how many replicas touched the same tickets, not on how many exist.
- Writes on one replica are always informed. Two agents on one machine never produce a conflict by overwriting each other. Compare-and-set guards on writes catch that case instead ([ADR-0021](0021-mcp-tool-surface.md), [ADR-0008](0008-semantic-conflicts-and-inbox.md)).
- A future project-level op that needs causality across tickets would need a wider `seen`. The MAY clause allows that without a format change.
- The prefix property assumes a replica commits all its pending changes together and nobody edits the data branch by hand. Matyan's own sync commits every pending file at once (runtime.md section 9.4). A hand `git` operation on the data branch, such as committing only some files, could break the property; the validity gate catches deleted files, not that.
- A state directory copied to another machine at the same absolute path keeps its ID. Sync detects that case when a merge brings in a change with this replica's own ID, and then creates a new ID (runtime.md section 4). Convergence never depends on unique replica IDs; a duplicate only weakens conflict detection until it is found.
- Follow-up: property tests that generate replica histories with the prefix property, and check that bounded and full maps give the same fold.
