---
id: ADR-0013
title: The human UI is a TUI
status: accepted
date: 2026-12-20
tasks: [T-0010]
supersedes: []
superseded_by:
---
## Context
Open question 11: a TUI or a small local web board for milestone M6. The UI needs a board, ticket detail, the inbox, a sync button with status (pending changes, ahead/behind, last fetch), and the conflict-review screen from [ADR-0008](0008-semantic-conflicts-and-inbox.md). The human works next to many agents, often in terminals and over SSH. On 2026-12-20 the human delegated the choice: "for UI will use whatever you decide" ([clarifications.md](../architecture/clarifications.md)).

## Options
### A. TUI (`ratatui` + `crossterm`)
Pros: part of the one binary (`matyan ui`); works over SSH and in tmux next to the agents; links the engine like any other client; few dependencies; no server, port or browser. Cons: long texts side by side are cramped; limited mouse use; less familiar to people who avoid terminals.

### B. Local web board
An HTTP server in the binary serves embedded web assets. Pros: richer layout, drag and drop, better text diffs. Cons: an HTTP stack and a front-end build pipeline; port handling; any local process or web page can reach a localhost server, so it needs protection against cross-site requests and DNS rebinding; over SSH it needs port forwarding.

### C. Both
Cons: twice the work for one user.

## Decision
A. Decided by Claude under the human's explicit delegation of the UI choice (2026-12-20), and accepted on that basis.

Screens:
- **Board:** columns by status category (todo, active, blocked, review, done).
- **Ticket detail:** fields, description, notes and claim. Long text is edited in `$EDITOR`.
- **Inbox:** unresolved conflicts, unanswered questions, tickets in review.
- **Conflict review:** the candidates side by side, each with its value, actor, machine and time, next to the merged result. Actions: keep, take ours, take theirs, edit, delete ticket, dismiss, keep all, and split for an ID collision.
- **Status bar and sync key:** pending changes, ahead/behind, last fetch time, and the result of the last sync.

## Consequences
- Easier: no new runtime pieces; the TUI is one more engine client ([ADR-0003](0003-no-daemon-in-v1.md)).
- Without a daemon nothing notifies the TUI of changes. It refreshes on a short timer and on a key press.
- Harder: diffs of long descriptions need care in a narrow terminal.
- A web board can come later as another engine client; nothing in the format prevents it.
- Follow-up: the M6 tasks; check `crossterm` on the Windows console.
