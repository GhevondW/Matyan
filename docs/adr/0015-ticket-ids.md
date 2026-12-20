---
id: ADR-0015
title: Random short ticket IDs with a project prefix
status: accepted
date: 2026-12-20
tasks: [T-0006]
supersedes: []
superseded_by:
---
## Context
The brief: IDs are random short strings with a project prefix (for example `lu-7f3k`), never sequential counters. T-0006 asks for the alphabet, the length, the collision probability at the expected scale, and what happens on a collision. Humans read, type and say IDs, and IDs appear in every agent response, so short matters.

## Options
### A. Sequential numbers
Cons: they need coordination across replicas, which git sync can't give, and they collide whenever two machines create tickets between syncs. Excluded by the brief.

### B. Random IDs: the prefix plus 5 characters from a 32-character alphabet
Pros: short; no coordination. Cons: collisions are possible between replicas.

### C. IDs derived from the content hash of the creating change
Pros: deterministic. Cons: the ID must be inside the change, which is what gets hashed, so it can't come from that hash; and a short piece of a hash collides as often as random characters.

### D. Longer random IDs (8 or more characters)
Pros: collisions become negligible. Cons: harder to read and type; more tokens in every response.

## Decision
B:
- An ID is `<prefix>-<5 chars>` over the alphabet `0123456789abcdefghjkmnpqrstvwxyz`. It leaves out `i`, `l`, `o` and `u`, which are easy to confuse and make accidental words. That gives 32^5 = 33,554,432 IDs.
- The characters come from OS randomness. A new ID that already exists locally is drawn again, so local collisions never happen.
- format.md section 7 accepts 4 to 12 characters, so the length can grow later without a format change.

Collisions can only happen between tickets created on different replicas between two syncs. If one replica creates a tickets and another creates b in that window, the chance of any collision is about a·b / 33.5 million: about 0.03% for 100 each, and about 3% for 1,000 each (for example, two bulk imports at once). A collision is a `create` conflict (format.md section 8.7). Both tickets fold into one, and the conflict has no implicit resolution, so it stays in the inbox.

Decided by Claude under the human's fast-track delegation (2026-12-20), and accepted by the human on 2026-12-20 ("approve nex steps continue"; [clarifications.md](../architecture/clarifications.md)).

## Consequences
- Easier: IDs are short, cheap and safe to generate offline.
- Harder: a collision merges two unrelated tickets until a person or an agent splits them. The split is a conflict choice: one candidate keeps the ID, and the other candidates' creating ops are copied to a new ticket linked `split_from:<id>` (`docs/spec/mcp.md` section 3.7). Later edits stay on the original ID, so a human should check both tickets.
- Bulk imports (milestone M5) should sync first and run on one replica, to keep the window small.
