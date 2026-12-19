---
id: T-0006
title: Design op storage, IDs, compaction and format evolution
status: done
milestone: P1
depends_on: [T-0002, T-0003, T-0007]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Open questions 3 and 10. Decide how granular op files are, how they are laid out on disk, how IDs are made, how snapshots or compaction work without breaking the add-only rule, and how the format is versioned.

## Acceptance criteria
- [x] Granularity: one op per file, or one batch per file (an atomic change to several fields), with the effect on file counts, git performance and atomicity.
- [x] Directory layout and file names that are unique without coordination and keep directories small enough for git and every OS, including Windows path limits and case-insensitive file systems.
- [x] Ticket IDs: alphabet, length, collision probability at the expected scale, and what happens on a collision.
- [x] Actor identity and provenance carried by each op, including how the actor ID used to break HLC ties is formed.
- [x] Op encoding: plain JSON, with a canonical form (for example RFC 8785) if file names or validation hash the content.
- [x] How a changed, truncated or foreign op file is detected (for example a content hash in its name), feeding the validity gate in T-0011.
- [x] Alternative considered: adopting an existing CRDT format (for example Automerge) instead of our own op schema. It is judged on readability by agents and humans, git diffs, fit with the brief's merge rules, and the cost of a second compatible implementation.
- [x] Compaction and snapshots: options (none; immutable snapshot files that summarize a prefix of the ops; a per-ticket archive) and how a fold uses them while staying deterministic and add-only. Estimated repo growth over a busy year.
- [x] Versioning: where the version lives, how an older binary treats a newer op or unknown fields (keep them and write them back unchanged), and how migrations work without rewriting files.
- [x] Proposed ADR(s); the storage section of `docs/architecture/ARCHITECTURE.md` is written.
- [x] Any challenge to a brief decision in this area is stated with reasons.

## Notes
Conflict detection (T-0013) may need each op to record what it was based on. Agree that field with T-0013 before fixing the op shape.

## Handoff
Done under the fast track (the human's instruction, 2026-12-20, see `docs/architecture/clarifications.md`): the decisions are ADRs in `docs/adr/` and the details are in `docs/spec/`. The Phase 1 gate was waived by the human. Covered by ADR-0004, ADR-0014, ADR-0015, ADR-0018, format.md.
