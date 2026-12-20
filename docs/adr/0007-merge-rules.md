---
id: ADR-0007
title: Per-field merge rules, description merge and claim leases
status: accepted
date: 2026-12-20
tasks: [T-0008]
supersedes: []
superseded_by:
---
## Context
The brief fixes the merge rule for each kind of data (section 4, Storage). Two rules need detail. Description text (open question 5): a 3-way merge; if hunks overlap, the later edit wins and the other is kept as a revision comment. Claims (open question 6): earliest HLC wins, with leases, while sync is manual. Every rule must give the same state for the same set of changes in any order, and must not depend on the reader's clock.

## Options
### Description text
- **A. A text CRDT (Automerge, Yjs).** Pros: no overlaps at all. Cons: a binary history; concurrent edits of one sentence interleave characters into garbled text; it is not the brief's rule; hard to reimplement.
- **B. Last writer wins on the whole text, with history.** Pros: trivial. Cons: loses concurrent edits even when they touch different paragraphs.
- **C. A line-based 3-way merge against the version the writer started from.** Pros: keeps edits that don't overlap; matches the brief. Cons: the diff must be specified exactly, so that every implementation produces the same result. A word-based merge was rejected: noisier results and a longer spec.

### Claims
- **A. The earliest claim holds until it is released.** Cons: a crashed agent holds its ticket forever.
- **B. Leases checked against the reader's clock inside the fold.** Cons: state would depend on the clock, so replicas would not converge.
- **C. Leases evaluated in the HLC time of the writing change, with renewal, informed takeover and forced release.** Pros: deterministic; an expired claim can be taken over. Cons: expiry follows the writer's clock, so clock skew shifts it.

## Decision
C for both, with the brief's other rules, as specified in format.md section 8:
- `status`, `priority`, `title`, `assignee`, `type`, `deleted` and extra fields: last writer wins in total order (section 8.2).
- `labels`, `deps`, `links` and extra set fields: add-wins observed-remove sets (section 8.3).
- Notes (comments, handoffs, work log): append only (section 8.4).
- Description: a `desc` op carries the full new text and its `base`. It fast-forwards when the base is the head; otherwise `merge3` runs with a fixed longest common subsequence. On overlap the later text wins, and the losing text is kept as a synthetic `revision` note (section 8.5).
- Claims: earliest HLC wins. A lease runs from the claiming change's HLC. The holder renews; anyone may take over after expiry, or with `takeover` if they saw the current claim. Losers are listed in `lost` and told on their next tool call (section 8.6). Whether a ticket is claimed *now* is decided at query time with the local clock. The default lease is 1800 s (`lease_s` setting).
- Delete: `set deleted true` is the tombstone; `set deleted false` restores the ticket.

With manual sync, two machines can both believe they hold a claim until they sync. The earlier claim then wins and the other agent is told. `sync_before_claim` shrinks that window.

Decided by Claude under the human's fast-track delegation (2026-12-20), and accepted by the human on 2026-12-20 ("approve nex steps continue"; [clarifications.md](../architecture/clarifications.md)).

## Consequences
- Easier: each rule is a pure function of the set of changes, so test vectors can pin it down.
- Harder: `merge3` and its tie-breaking must be identical across implementations. The LCS table is quadratic in the number of lines, which is acceptable for descriptions of at most 64 KiB.
- Clock skew moves lease expiry by the size of the skew ([ADR-0005](0005-hybrid-logical-clock.md)).
- Follow-up: a golden test vector for every rule and for every conflict case in [ADR-0008](0008-semantic-conflicts-and-inbox.md).
