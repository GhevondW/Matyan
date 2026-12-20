---
id: ADR-0005
title: Hybrid logical clock, total order and clock skew
status: accepted
date: 2026-12-20
tasks: [T-0007]
supersedes: []
superseded_by:
---
## Context
The brief orders ops by a hybrid logical clock (HLC), with ties broken by actor ID. Open question 4 asks for the details and for how clock skew is handled. Two constraints shape the answer. The fold must give the same state on every replica, so validity cannot depend on the reader's clock. And several processes of one replica write changes, so they must share one clock ([ADR-0003](0003-no-daemon-in-v1.md)).

## Options
### A. Reject changes whose time is too far ahead
Pros: limits the damage from a bad clock. Cons: validity then depends on who reads and when. Two replicas can disagree on which changes are valid and never converge. A rejected change can't be fixed, because files are immutable.

### B. Clamp far-future times when reading
Cons: the same problem as A: the clamped value depends on the reader's clock.

### C. Accept every time; warn when a change is more than 10 minutes ahead
Pros: validity stays independent of any clock; causality always holds. Cons: a machine with a fast clock wins last-writer-wins races and can expire leases early, and it drags every replica's HLC forward until real time catches up.

For persistence, a clock file per replica was also considered. It is extra state that can be lost or drift from the data; the greatest HLC present in the data is enough.

## Decision
C, as specified in format.md sections 5 and 6:
- An HLC is (wall milliseconds in UTC, counter). Its text form is `YYYY-MM-DDTHH:MM:SS.mmmZ/<counter>`.
- A new HLC is generated only under the project write lock, from the system clock and the greatest HLC of all changes present. No clock file is kept; the index knows the maximum.
- Receiving remote changes needs no separate clock update. After a merge they are present, so the next HLC is above them.
- The total order of changes is (HLC, replica ID, change ID).

**This changes the brief's tie-break** from actor ID to replica ID, then change ID. An actor ID does not identify a serial writer: many agent sessions share one replica, and two machines may have the same name. The replica is the unit that writes one change at a time, so (HLC, replica) is unique for valid data. The change ID keeps the order total even if a copy duplicated a replica ID.

The text form is not meant to sort as a string, because the counter is not padded. Nothing depends on string order: the fold compares parsed values, and file-name order is only a convenience for humans.

Decided by Claude under the human's fast-track delegation (2026-12-20), and accepted by the human on 2026-12-20 ("approve nex steps continue"; [clarifications.md](../architecture/clarifications.md)).

## Consequences
- Easier: one clock per replica, shared through the lock; no clock state to repair after a crash.
- Harder: a wrong clock is reported, not stopped. Its effects on last-writer-wins and on leases last until the clock is fixed and the affected values are written again.
- Open, to decide before M4 ([prior-art.md](../architecture/prior-art.md), finding F3): one change stamped far in the future pulls every replica's HLC forward, and a lease computed in HLC time then lasts far too long. Proposed fix: "claimed right now" uses the local time at which this replica first stored the holder's last claim change, plus the lease; and a change more than 10 minutes ahead raises a clock-skew item in the inbox. The deterministic fold does not change.
- Follow-up: property tests with skewed clocks; the warning shown by `matyan sync` and `matyan doctor`.
