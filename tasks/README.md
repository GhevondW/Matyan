# Local task tracking

> **Frozen since 2026-12-20.** Matyan tracks its own work now (T-0070). These files were imported with `matyan import`; each ticket keeps its T-ID as an alias. New work goes into Matyan; `LOG.md` stays the session log.

Until Matyan can track itself (milestone M5), work is tracked here in plain Markdown. M5 imports these files, so keep them in the format below.

## Files

- `T-NNNN-short-slug.md`: one file per task.
- `BOARD.md`: index of every task (id, title, status, milestone). Update it whenever a task's title, status or milestone changes.
- `LOG.md`: session log, newest entry first. Add an entry at the end of every session and at every checkpoint: date, what was done, decisions made, next step.

## Task file format

```markdown
---
id: T-0003
title: Fold engine with per-field merge rules
status: todo
milestone: M1
depends_on: [T-0001, T-0002]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
What the task achieves and why.

## Acceptance criteria
- [ ] A checkable statement.

## Notes
Context, links, open points, what it is blocked on.

## Handoff
Where you stopped, what's next, files touched. Update this before ending a session.
```

Rules that keep the files importable:

- The frontmatter has exactly these keys, in this order: `id`, `title`, `status`, `milestone`, `depends_on`, `created`, `updated`. Every value fits on one line. `depends_on` is a flow list (`[]` or `[T-0001, T-0002]`). Dates are `YYYY-MM-DD`. No comments.
- If a title contains `: ` or ` #`, put it in double quotes.
- The body has exactly these level-2 sections, in this order: `## Goal`, `## Acceptance criteria`, `## Notes`, `## Handoff`. Acceptance criteria are a checklist (`- [ ]`, `- [x]`).
- Set `updated` to today's date on every change.
- Commits made for a task end with a `Ticket: T-NNNN` trailer, the same trailer Matyan will use to link code commits.

## Statuses

| Status | Meaning |
|---|---|
| `todo` | Not started. |
| `in_progress` | Being worked on; the Handoff says where it stands. |
| `blocked` | Cannot continue; Notes say on what (a task, or a question for the human). |
| `review` | Work finished, waiting for the human (for example a gate approval). |
| `done` | Every acceptance criterion is checked and the tests pass. |

An agent may set a task to `done` once every acceptance criterion is checked and the tests pass. Accepting a milestone or passing a gate is the human's decision.

## Milestones

`P0` to `P3` are the phases before implementation (Bootstrap, Architecture, Spec, Plan). `M0` to `M6` are the implementation milestones (see `docs/plan.md`).

## IDs

`T-NNNN`, zero-padded, allocated in sequence: the next ID is the highest existing one plus one. Never reuse or renumber an ID. Sequential IDs are safe here only because one session creates tasks at a time; Matyan's own IDs are random for exactly this reason.

## Mapping for the M5 import (tentative, settled in Phase 2)

| Here | In Matyan |
|---|---|
| `id` | the link `alias:<id>`; commands accept it as an ID |
| `title`, `status` | title, status |
| `milestone` | the label `milestone:<value>` |
| `depends_on` | dependencies |
| `created`, `updated` | kept in the extra field `import` (op timestamps can't be backdated) |
| Goal, Acceptance criteria, Notes | description |
| Handoff | the latest handoff note |
| `LOG.md` | decided in M5 |
