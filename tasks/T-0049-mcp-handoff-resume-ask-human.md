---
id: T-0049
title: MCP handoff, resume and ask_human tools
status: done
milestone: M2
depends_on: [T-0045]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The tools that let agent work survive sessions (brief section 1) and bring the human only real decisions: `handoff`, a first `resume`, and `ask_human`.

## Acceptance criteria
- [x] `crates/matyan-engine/src/handoff.rs`: `handoff(ticket, text, status, release)` as one change (a `handoff` note, optional status, optional release); `resume(ticket)` returns the ticket, its latest handoff, the notes since and the claim state.
- [x] MCP tools `handoff`, `resume` and `ask_human` (writes an `ask` op, returns its short ask ID) with the parameters and output of `docs/spec/mcp.md`, as far as they don't need M4 (the full resume bundle and taking claims back are T-0063; answers as notices are T-0064).
- [x] `crates/matyan-engine/tests/handoff_basic.rs` and `crates/matyan-mcp/tests/session_tools.rs`: a handoff in one session and a resume in a new session (another session ID) return the same facts; `ask_human` shows up in the inbox query; the mcp.md examples these tools can already produce are reproduced byte for byte.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** mcp-d.
**Owns:** `crates/matyan-engine/src/handoff.rs`, `crates/matyan-engine/tests/handoff_basic.rs`; `crates/matyan-mcp/src/tools/handoff.rs`, `src/tools/resume.rs`, `src/tools/ask_human.rs`, `tests/session_tools.rs`.

## Handoff
Done in merge 7a8465b (matyan-mcp): 12 tools on the engine, byte-identical to the CLI's --compact, 41 tests incl. an 8-session claim race; demo/m2.sh. Follow-ups (mcp.md example fixes and token caps, compact gaps) are tracked in T-0076.
