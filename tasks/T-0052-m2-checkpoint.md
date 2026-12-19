---
id: T-0052
title: M2 checkpoint with demo script
status: done
milestone: M2
depends_on: [T-0050, T-0051]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Close M2: agents can work through Matyan over MCP on one machine. Then stop for approval.

## Acceptance criteria
- [x] `scripts/check.sh` passes and CI is green on all three OSes.
- [x] `demo/m2.sh` with `demo/mcp_session.py` (run with `python3 -I`; JSON-RPC over stdio to `matyan mcp`): two agent sessions on one project; one creates and claims a ticket, the other is refused; a handoff, then a resume in a new session; an `ask_human`; the token table printed.
- [x] `README.md` explains how to register `matyan mcp` with an MCP client such as Claude Code. The measured sizes and any proposed changes to `docs/spec/mcp.md` go to the human for approval.
- [x] `tasks/LOG.md` and `tasks/BOARD.md` updated, a summary given, and work stops until the human approves M2.

## Notes
**Lane:** coordinator. **Owns:** `demo/m2.sh`, `demo/mcp_session.py`, `README.md`, `tasks/LOG.md`, `tasks/BOARD.md`.

## Handoff
Done in merge 7a8465b (matyan-mcp): 12 tools on the engine, byte-identical to the CLI's --compact, 41 tests incl. an 8-session claim race; demo/m2.sh. Follow-ups (mcp.md example fixes and token caps, compact gaps) are tracked in T-0076.
