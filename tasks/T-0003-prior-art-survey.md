---
id: T-0003
title: Survey prior art and summarize what to copy and avoid
status: todo
milestone: P1
depends_on: [T-0001]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Briefly study existing git-backed and agent-focused trackers, so Matyan copies what works and avoids known traps.

## Acceptance criteria
- [ ] `docs/architecture/prior-art.md` covers Beads, Backlog.md and git-bug, plus a few other relevant tools (candidates: git-appraise, Radicle collaborative objects, Fossil tickets, git-issue, Bugs Everywhere).
- [ ] For each tool: data model, storage layout, merge and conflict strategy, how conflicts are shown to the user, sync, agent integration (MCP or CLI), and known problems its users report.
- [ ] It ends with a "copy" list and an "avoid" list, each item tied to a Matyan decision or open question.
- [ ] Claims about each tool link to its docs or source, with the date checked.

## Notes
Keep it brief: a few paragraphs per tool, not a full review. Read-only research, no spikes. Can run in parallel with T-0002.

## Handoff
Not started.
