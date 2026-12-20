---
id: ADR-0014
title: Format versioning with a per-change version and an upgrade-to-sync gate
status: accepted
date: 2026-12-20
tasks: [T-0006]
supersedes: []
superseded_by:
---
## Context
Open question 10: how the format is versioned, how migrations work, and how fields a version doesn't recognize are kept. Files are immutable, so a migration cannot rewrite them. Replicas upgrade at different times, and two replicas must never fold the same data into different states without noticing.

A naive "refuse newer versions" combined with the validity gate ([ADR-0009](0009-validity-gate.md)) would let one upgraded machine lock every older machine out of its own project. Beads hit the related problem: its migrations require every client to stop and upgrade, and one of them makes stores impossible to merge ([prior-art.md](../architecture/prior-art.md), finding F5).

## Options
### A. A version per change; readers refuse versions they don't know
Each change carries `v`. It goes up only when fold semantics change, including new op types; additive data keeps `v`. Pros: precise; data an old reader can't fold is refused, never misread. Cons: an older client must not fold newer changes, so it must stop somewhere: at open, or before the merge.

### B. One version for the whole project, with migrations that rewrite files
Cons: rewriting breaks immutability and the add-only merge; replicas that still hold the old files merge them back.

### C. Unknown op types kept as no-ops (git-bug)
Pros: old readers keep working. Cons: an old reader then folds a different state from a new one, without noticing, unless every new op is truly ignorable; and "ignorable" needs its own marking rules.

### D. Best effort: readers skip what they don't understand
Cons: two versions fold the same data differently, silently. Convergence is lost.

## Decision
A, with the gate placed at the merge, as specified in format.md section 11:
- `v` goes up only for fold changes. Unknown keys, extra `set`/`add` fields, unknown note kinds and unknown config keys are additive and keep `v = 1`.
- Writers stamp each change with the lowest `v` that can express it, so old clients keep working until a new feature is actually used.
- A change with an unsupported `v` that arrives by sync fails the gate and is not merged. The sync stops with "upgrade Matyan to sync", and the local project stays open for reading and writing.
- A project whose local files already hold an unsupported `v` is not opened.
- A reader that supports several versions folds each change by the rules of that change's own `v`.
- The manifest has its own version (`matyan = 1`, format.md section 2).

Decided by Claude under the human's fast-track delegation (2026-12-20), and accepted by the human on 2026-12-20 ("approve nex steps continue"; [clarifications.md](../architecture/clarifications.md)).

## Consequences
- Easier: nothing is ever misread. Unknown keys survive automatically, because change files are never rewritten. An older machine keeps working locally after another machine upgrades.
- The index must keep each change's raw JSON, or at least its extra fields, so outputs can show data the client doesn't model.
- Harder: an older machine cannot sync until it upgrades, and its local changes wait unpushed. Sync status and the error must name the version needed.
- Ignorable op types (option C) can be added in a later version if a real need appears.
- Follow-up: test vectors with unknown keys and extra fields; tests that an incoming `v = 2` stops the merge and leaves the project open, and that a local `v = 2` file keeps it closed.
