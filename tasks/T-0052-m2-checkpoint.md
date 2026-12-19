---
id: T-0052
title: M2 checkpoint with demo script
status: todo
milestone: M2
depends_on: [T-0050, T-0051]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Close M2: agents can work through Matyan over MCP on one machine. Then stop for approval.

## Acceptance criteria
- [ ] `scripts/check.sh` passes and CI is green on all three OSes.
- [ ] `demo/m2.sh` with `demo/mcp_session.py` (run with `python3 -I`; JSON-RPC over stdio to `matyan mcp`): two agent sessions on one project; one creates and claims a ticket, the other is refused; a handoff, then a resume in a new session; an `ask_human`; the token table printed.
- [ ] `README.md` explains how to register `matyan mcp` with an MCP client such as Claude Code. The measured sizes and any proposed changes to `docs/spec/mcp.md` go to the human for approval.
- [ ] `tasks/LOG.md` and `tasks/BOARD.md` updated, a summary given, and work stops until the human approves M2.

## Notes
**Lane:** coordinator. **Owns:** `demo/m2.sh`, `demo/mcp_session.py`, `README.md`, `tasks/LOG.md`, `tasks/BOARD.md`.

## Handoff
Not started.
