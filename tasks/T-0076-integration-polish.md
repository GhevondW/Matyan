---
id: T-0076
title: Integration polish after the M2, M3 and M6 merges
status: done
milestone: M4
depends_on: [T-0052, T-0060, T-0075]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Close the gaps the M2 and M6 agents found where their crates meet the engine, so CLI, MCP and TUI behave identically.

## Acceptance criteria
- [x] `UpdateRequest` takes per-conflict resolutions (`Vec<(conflict, choice, pick)>`), an optional comment and a forced release, written as one change; the TUI and MCP use it.
- [x] The TUI's sync key and status bar use the engine's sync and status (ahead, behind, last fetch).
- [x] `compact::conflict_detail` matches mcp.md 5.2 (hunks, revision note line, choices line); `resume` context count and `detail: full`.
- [x] The CLI's `--compact` notices match MCP's (sorted, held beyond 10, no repeats of conflicts shown in the body, description base recorded).
- [x] mcp.md example and cap fixes reported by the MCP agent are applied, and the example tests have no known deviations.
- [x] CLI tests for `matyan mcp` over stdio and an 8-process claim race.

## Notes
Found by the MCP and TUI agents on 2026-12-20.

## Handoff
Done in merge 9180fe9: sync in MCP and TUI, one-change resolves, CLI/MCP notice parity, byte-exact mcp.md examples.
