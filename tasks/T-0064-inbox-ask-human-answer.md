---
id: T-0064
title: Inbox, ask_human and answer
status: todo
milestone: M4
depends_on: [T-0060]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The human's inbox (brief section 4): questions from agents, conflicts and tickets waiting for review in one place, and answers that reach the agent that asked.

## Acceptance criteria
- [ ] `inbox.rs`: the inbox of format.md 8.9 (unanswered asks, unresolved conflicts except `claim`, tickets in category `review`) with stable item IDs and counts; `answer(ask, text)` writes an `answer` op (an option may be picked by number).
- [ ] The answer reaches the asking agent: the `answered` notice on the asking session's next call (`notices/answers.rs`), and in `get` and `resume` of the referenced ticket.
- [ ] `ask_human` supports options and a ticket reference per `docs/spec/mcp.md`; `matyan inbox`, `matyan ask` and `matyan answer` per `docs/spec/cli.md`.
- [ ] Tests: `crates/matyan-engine/tests/inbox.rs`; `crates/matyan-mcp/tests/answers.rs` (ask, answer as the human, the notice arrives exactly once); `crates/matyan-cli/tests/cli_inbox.rs`.
- [ ] `scripts/check.sh` passes.

## Notes
**Lane:** workflow-d.
**Owns:** `crates/matyan-engine/src/inbox.rs`, `tests/inbox.rs`; `crates/matyan-mcp/src/notices/answers.rs`, `tests/answers.rs`; `crates/matyan-cli/src/cmd/inbox.rs`, `src/cmd/ask.rs`, `src/cmd/answer.rs`, `tests/cli_inbox.rs`; edits `crates/matyan-mcp/src/tools/ask_human.rs`.

## Handoff
Not started.
