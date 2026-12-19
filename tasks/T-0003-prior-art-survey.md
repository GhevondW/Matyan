---
id: T-0003
title: Survey prior art and summarize what to copy and avoid
status: done
milestone: P1
depends_on: [T-0001]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Briefly study existing git-backed and agent-focused trackers, so Matyan copies what works and avoids known traps.

## Acceptance criteria
- [x] `docs/architecture/prior-art.md` covers Beads, Backlog.md and git-bug, plus a few other relevant tools (candidates: git-appraise, Radicle collaborative objects, Fossil tickets, git-issue, Bugs Everywhere).
- [x] For each tool: data model, storage layout, merge and conflict strategy, how conflicts are shown to the user, sync, agent integration (MCP or CLI), and known problems its users report.
- [x] It ends with a "copy" list and an "avoid" list, each item tied to a Matyan decision or open question.
- [x] Claims about each tool link to its docs or source, with the date checked.

## Notes
Keep it brief: a few paragraphs per tool, not a full review. Read-only research, no spikes. Can run in parallel with T-0002.

## Handoff
Done: `docs/architecture/prior-art.md` (Beads, Backlog.md, git-bug, Radicle COBs, git-appraise, Fossil, git-issue, Automerge as a format; 82 links checked 2026-12-20). Its seven findings F1–F7 were routed into format.md (F5, F6), runtime.md (F4, F7), mcp.md/cli.md (F1, F2), and ARCHITECTURE.md's unresolved list (F3).
