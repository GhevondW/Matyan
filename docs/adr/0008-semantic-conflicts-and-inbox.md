---
id: ADR-0008
title: Semantic conflicts are recorded by the fold and reviewed in the inbox
status: accepted
date: 2026-12-20
tasks: [T-0013]
supersedes: []
superseded_by:
---
## Context
Requirement R1 ([clarifications.md](../architecture/clarifications.md)): git merges never conflict, because files are only added, but two valid writes can still disagree. The human must be able to fix such conflicts easily, in the UI or through an agent: choose the state of the tickets, update statuses, titles and text, remove tickets that are not needed, or set the conflict aside and keep things as they are. The fix becomes the current state everywhere. Open questions: does sync stop, or merge and flag; where are conflicts kept; is review per field or a whole-project "ours vs remote" screen; may agents resolve.

## Options
### Policy
- **A. Sync stops until a human resolves.** Pros: nothing takes effect unseen. Cons: it brings back merge conflicts in another form; agents stall; the stop happens on whichever machine syncs; replicas need an "unmerged" state.
- **B. Sync merges, the merge rules pick a result, and the conflict is flagged.** Pros: state is always defined and the same everywhere; agents keep working. Cons: a wrong automatic result is live until someone looks.

### Where conflicts are kept
- **A. Clients write a conflict record when they notice one.** Cons: replicas notice at different times and would write duplicate or different records.
- **B. The fold derives conflicts from the set of changes.** Pros: every replica finds the same conflicts, with the same IDs and the same resolutions, and no extra writes.

### Review granularity
- **A. A whole-project "ours vs remote" screen.** Cons: a conflict is not always between this machine and the remote; two other machines can conflict.
- **B. Per conflict, grouped by ticket, with a filter for the conflicts the last sync brought in.** Pros: covers every case and still gives a "what did this sync change" view.

Prior art supports B for policy and for granularity. Beads' `bd sync` halts on a conflict and keeps halting until an operator resolves it, and its `--ours`/`--theirs` replaces the whole row, so the user must reapply the other side's edits by hand ([prior-art.md](../architecture/prior-art.md), "Avoid" item 3).

## Decision
B in all three, as specified in format.md section 8.7:
- Kinds: `field` (concurrent different values), `desc` (overlapping description edits), `claim` (concurrent claims), `delete` (a delete concurrent with other edits), `create` (an ID collision). A dependency `cycle` is derived at query time and disappears once the cycle is broken.
- The inbox (section 8.9) lists unresolved conflicts except `claim`, unanswered `ask_human` questions, and tickets in a `review` status. Claim conflicts go to the losing agent as a notice ([ADR-0021](0021-mcp-tool-surface.md)).
- A resolution is one change: the ops that set the chosen state, plus a `resolve` op naming the conflict.
  - **keep**: accept the merged result; `resolve` only.
  - **take ours / take theirs**: `set` (or `desc`) with that candidate's value, plus `resolve`.
  - **edit**: `set`, `desc`, `add` or `remove` with new values, plus `resolve`.
  - **delete ticket**: `set deleted true`, plus `resolve`.
  - **dismiss**: set the conflict aside and keep the state as it is; `resolve` only.
  - **keep all**: one change with a `resolve` (choice `keep`) for every listed conflict.
  - **split** (ID collisions only): one candidate keeps the ID and the others move to a new ticket.
- A later informed write also resolves a conflict, so an agent that simply fixes the field clears it.
- Agents may resolve conflicts through MCP `update`. A project setting can restrict that later.

Decided by Claude under the human's fast-track delegation (2026-12-20), and accepted by the human on 2026-12-20 ("approve nex steps continue"; [clarifications.md](../architecture/clarifications.md)).

## Consequences
- Easier: sync never blocks; every resolution converges like any other write.
- Conflicts only arise between replicas (machines or clones). Writes by agents on the same machine are always informed ([ADR-0006](0006-causality-with-seen-vectors.md)), so one agent overwriting another's field there is not a conflict. Claims and the compare-and-set guards `if_rev` and `if_status` ([ADR-0021](0021-mcp-tool-surface.md)) cover that case: a stale write is refused under the lock, before anything is written.
- An ID collision merges two unrelated tickets until someone splits them. `docs/spec/mcp.md` section 3.7 defines the split ([ADR-0015](0015-ticket-ids.md)).
- Follow-up: the conflict-review screen in the TUI ([ADR-0013](0013-human-ui-tui.md)) and the matching CLI commands; test vectors for every kind.
