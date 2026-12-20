---
id: ADR-0012
title: Generated Markdown views with hash-based detection of hand edits
status: accepted
date: 2026-12-20
tasks: [T-0010]
supersedes: []
superseded_by:
---
## Context
The brief: Markdown views are generated locally and gitignored, so agents and editors can read and grep plain files; if a view is edited by hand, the difference becomes ops. Open question 7: the view format, and how hand edits are detected. There is no daemon ([ADR-0003](0003-no-daemon-in-v1.md)), so nothing runs between commands.

## Options
### Format
- **A. One Markdown file per ticket with a frontmatter block, plus `INDEX.md`.** Pros: the same shape as `tasks/*.md`; easy to read, grep and edit. Cons: frontmatter must be parsed leniently and written exactly.
- **B. One JSON file per ticket.** Pros: trivial to parse. Cons: unpleasant to edit by hand; agents read tickets over MCP anyway.
- **C. One big file.** Cons: slow to regenerate; any edit means diffing everything.

### Detecting edits
- **A. A file watcher.** Cons: needs a long-lived process.
- **B. Check at sync only.** Cons: edits sit unnoticed and race with more state changes.
- **C. Record a hash of each generated file and compare before each command.** Pros: no process needed; edits become ops before anything else reads the state.

## Decision
A and C, as specified in format.md section 12:
- Views live in `<manifest dir>/.matyan/views/`: `<ticket-id>.md` for every ticket that is not deleted, and `INDEX.md`. They are regenerated after every write.
- Editable: `title`, `status`, `priority`, `assignee`, `type`, `labels`, `deps`, `links` and the Description section. Edits elsewhere are ignored with a warning.
- `.matyan/views/.generated.json` records, per ticket, the hash of the file as generated and the description `head` at that time.
- Before each command, the client compares every view with its hash. Each changed view becomes one change: `set` for changed scalars, `add`/`remove` for set differences, `desc` with `base` set to the recorded head.

Refinements, now also in format.md section 12:
- `.generated.json` also records the generated value of every editable field. A hand edit is the difference between the file and those values. With only a hash, the file could be diffed only against the current state, and that would revert newer changes.
- If a scalar field the human changed has also changed in the state since the view was generated, the client writes nothing for that field and reports it. The description is safe because `desc` carries a `base`, and set differences add or remove single elements. A scalar has no base, and a write on the same replica always counts as informed, so it would silently undo the newer value.
- A deleted view is regenerated; deleting a view never deletes a ticket. A view that does not parse is reported and left alone until it is fixed.

Decided by Claude under the human's fast-track delegation (2026-12-20), and accepted by the human on 2026-12-20 ("approve nex steps continue"; [clarifications.md](../architecture/clarifications.md)).

## Consequences
- Easier: agents and editors get plain files; hand edits need no special tool.
- Harder: every command checks every view of its worktree. A stat of size and mtime comes first, and only changed files are hashed (runtime.md section 15). Views in a worktree where no command runs go stale until one does.
- Follow-up: the frontmatter grammar (quoting, lists) and round-trip tests; a test for the stale-view rule.
