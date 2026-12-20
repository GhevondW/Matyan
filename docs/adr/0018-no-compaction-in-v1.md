---
id: ADR-0018
title: No compaction or snapshots in v1
status: accepted
date: 2026-12-20
tasks: [T-0006]
supersedes: []
superseded_by:
---
## Context
Open question 3 asks how compaction or snapshots work without breaking the add-only rule. Change files are never modified or deleted ([ADR-0004](0004-change-files.md)), so history only grows. format.md section 13 estimates the scale: five busy agents writing 50 changes a day each make about 90,000 changes a year, about 32 MB of raw JSON before git compression.

## Options
### A. No compaction in v1
Pros: nothing to specify or verify; one source of truth. Cons: an index rebuild and a cold clone take time proportional to all history.

### B. Add-only snapshot files
A snapshot under `snapshots/` states exactly which change IDs it summarizes, and the state they fold to. Pros: fast cold starts; no file is deleted. Cons: a reader must either verify a snapshot (refold, which saves nothing) or trust it (a second source of truth that can be wrong); it needs a new format version.

### C. Rewrite history: squash old changes and delete their files
Cons: breaks immutability and the add-only merge; any replica that still has the old files merges them back. Not allowed.

### D. Partial clones or sparse checkouts of old months
Cons: the fold needs every change.

## Decision
A. The day-to-day cost is carried by the index, which is updated one change at a time; only a rebuild or a cold start reads everything. `snapshots/` stays reserved (format.md section 3) for a later version that adopts B.

Decided by Claude under the human's fast-track delegation (2026-12-20), and accepted by the human on 2026-12-20 ("approve nex steps continue"; [clarifications.md](../architecture/clarifications.md)).

## Consequences
- Easier: v1 has one source of truth and nothing to keep in step with it.
- Harder: rebuild time and repo size grow linearly. The size of one change stays bounded, because `seen` lists only replicas that wrote to the same tickets ([ADR-0006](0006-causality-with-seen-vectors.md)).
- Refresh must not rescan all history on every command, which is what made git-bug and Backlog.md slow ([prior-art.md](../architecture/prior-art.md), "Avoid" item 10). Without compaction, that is the index's job: it remembers which files it has read.
- Follow-up: in M1, measure rebuild time and repo size on a generated year of data; revisit this decision when a rebuild takes more than a few seconds.
