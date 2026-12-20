---
id: ADR-0004
title: One immutable, content-addressed change file per atomic edit
status: accepted
date: 2026-12-20
tasks: [T-0006]
supersedes: []
superseded_by:
---
## Context
The brief requires that the data directory only gains new, immutable files, so that git merges are always clean. Open question 3 asks how granular op files are and how they are laid out. T-0006 also asks for names that are unique without coordination and safe on Windows and on case-insensitive file systems, and for a way to detect a changed, truncated or foreign file (input to the validity gate, [ADR-0009](0009-validity-gate.md)). It asks to consider an existing CRDT format instead of our own op schema.

## Options
### A. One op per file
Pros: the simplest unit. Cons: creating a ticket with a title and a status is three files, and a crash can leave half of it; more files.

### B. One change (1 to 1000 ops) per file, named by its content hash
Pros: a multi-field edit is atomic (one rename); fewer files; the hash in the name detects any modification or truncation. Cons: hashes must be reproducible, so the JSON must be canonical; a hand-edited file is simply invalid.

### C. Append-only JSONL files (the approach Beads used before version 0.50)
Pros: few files. Cons: two machines appending to the same file produce git merge conflicts, which breaks "zero merge conflicts by construction". Beads users reported exactly that, and Beads needed a custom merge driver that was buggy for several releases ([prior-art.md](../architecture/prior-art.md), section 1). Per-actor files avoid the conflicts, but appending still edits a file, so content hashes and immutability are lost.

### D. Git objects and refs without working-tree files (the approach git-bug uses)
Pros: nothing in the tree; git's commit graph gives causality. Cons: opaque to agents, editors and grep; needs custom refspecs for fetch and push; harder to reimplement.

### E. An existing CRDT format such as Automerge
Pros: proven convergence. Cons: a binary format that agents cannot read and git cannot diff; its rules differ from the brief's (a text CRDT instead of a 3-way merge); a second implementation must port the whole library.

## Decision
B, as specified in format.md sections 3 and 4:
- Changes live in `ops/<YYYY-MM>/`, named `<YYYYMMDD>T<HHMMSSmmm>Z-<counter>-<id>.json`. Only `<id>` is authoritative.
- The bytes are canonical JSON (a subset of RFC 8785: integers only) plus one line feed. The change ID is the first 16 bytes of the SHA-256 of those bytes, in hex.
- A change holds at most 1000 ops, which bounds the file size. A bulk import writes several changes.

Names are about 60 ASCII characters and contain a hash that differs between files, so no two names differ only by case, and paths stay far below Windows limits. At the rate in format.md section 13, a month directory holds about 7,500 files, which git and every OS handle well.

Decided by Claude under the human's fast-track delegation (2026-12-20), and accepted by the human on 2026-12-20 ("approve nex steps continue"; [clarifications.md](../architecture/clarifications.md)).

## Consequences
- Easier: validity is a local, exact check on bytes and path (format.md section 4.3). Merges only add files. Agents and humans can read every change.
- Harder: every writer must produce canonical bytes exactly, and a second implementation must match them byte for byte. Change files cannot be edited by hand; the editable surface is the views ([ADR-0012](0012-generated-views.md)).
- The file count grows without bound in v1 ([ADR-0018](0018-no-compaction-in-v1.md)).
- Follow-up: test vectors for canonical JSON (escapes, non-ASCII text, the integer limits) and JSON Schemas for the change object and each op type.
