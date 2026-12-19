---
id: T-0068
title: M4 checkpoint with demo script
status: done
milestone: M4
depends_on: [T-0061, T-0062, T-0063, T-0064, T-0065, T-0066, T-0067]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Close M4: an agent can work through the queue on its own and bring the human only decisions. Then stop for approval.

## Acceptance criteria
- [x] `scripts/check.sh` passes and CI is green on all three OSes.
- [x] `demo/m4.sh` with `demo/mcp_session.py`: `next` with `claim`, work-log comments, `ask_human`; the human answers with `matyan answer` and the agent gets the `answered` notice; `handoff`; a new session `resume`s and continues; a conflict between two machines resolved with `matyan resolve`; an agent refused a `human_only` status; `matyan link scan` links a commit.
- [x] `README.md` describes the agent workflow; proposed spec changes are listed for the human.
- [x] `tasks/LOG.md` and `tasks/BOARD.md` updated, a summary given, and work stops until the human approves M4.

## Notes
**Lane:** coordinator. **Owns:** `demo/m4.sh`, `README.md`, `tasks/LOG.md`, `tasks/BOARD.md`; edits `demo/mcp_session.py`.

## Handoff
Done in merge 1111a74 (links, import, M4 workflow tests): link scan, 53 CLI-level workflow tests as an agent, three engine bug fixes; demo/m4.sh.
