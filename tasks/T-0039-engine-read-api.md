---
id: T-0039
title: Engine read API and output shapes
status: done
milestone: M1
depends_on: [T-0035, T-0036, T-0037]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The read side of the engine that the CLI, the MCP server and the TUI share, and the JSON shapes of `matyan ... --json`.

## Acceptance criteria
- [x] `read.rs`: `get`, `list`, `search`, `next`, `conflicts`, `inbox`, `resolve_id` (prefixes and aliases) and `project_context` (empty unless the project is trusted, D17), each after a refresh.
- [x] `dto.rs`: serializable shapes for the CLI's `--json` output as `docs/spec/cli.md` defines them, and plain structs the MCP formatter (T-0045) and the TUI read from.
- [x] `crates/matyan-engine/tests/read.rs`: shapes compared with JSON written out in the test from the examples of cli.md; prefix resolution; context hidden in an untrusted project; a change written by another process shows up.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** engine-b. **Owns:** `crates/matyan-engine/src/read.rs`, `src/dto.rs`, `tests/read.rs`.
MCP output is plain text with its own line formats (`docs/spec/mcp.md`); it is produced in `matyan-mcp`, not here.

## Handoff
Done in merge d5f57c5 (engine and M1 CLI): 276 workspace tests pass; demo/m1.sh runs end to end in dir mode, and branch mode works through matyan-git.
