---
id: T-0013
title: Design semantic conflict review and resolution
status: done
milestone: P1
depends_on: [T-0002, T-0008]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Requirement R1 in `docs/architecture/clarifications.md`. When two valid changes conflict (ours and the remote's, or two local agents), the human can review and fix the result easily in the UI or through an agent, and the fix becomes the current state.

## Acceptance criteria
- [x] A catalogue of semantic conflicts: concurrent writes to a last-writer-wins field, double claims, overlapping description edits, an edit against a delete, concurrent dependency links that form a cycle, a hand-edited view against a changed state, and any others the merge rules produce.
- [x] How the fold detects each one (what an op must record about what it saw), and where conflicts are kept, so that every machine finds the same conflicts.
- [x] Policies compared: sync stops until conflicts are resolved, or sync merges automatically and flags them for review (the brief's model); a recommendation.
- [x] Resolution actions: keep the merged result, take ours, take theirs, edit (status, title, text), delete the ticket. Each is saved as new ops and marks the conflict resolved on every machine.
- [x] UX for the human (inbox entry, side-by-side view in the UI, the CLI equivalent) and for agents (over MCP, does an agent resolve or only propose?), keeping the MCP tools at about 10.
- [x] Proposed ADR; the conflicts section of `docs/architecture/ARCHITECTURE.md` is written.
- [x] Any challenge to a brief decision in this area is stated with reasons.

## Notes
Raised by the human on 2026-12-20, during Phase 0. Feeds T-0010 (the UI must include the conflict-review screen).

## Handoff
Done under the fast track (the human's instruction, 2026-12-20, see `docs/architecture/clarifications.md`): the decisions are ADRs in `docs/adr/` and the details are in `docs/spec/`. The Phase 1 gate was waived by the human. Covered by ADR-0008, format.md 8.7, mcp.md, ui.md.
