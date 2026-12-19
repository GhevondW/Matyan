---
id: T-0061
title: Dependencies and ready work end to end
status: done
milestone: M4
depends_on: [T-0060]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
`next` that respects dependencies (brief, M4): agents get only work they can start, and humans see what blocks what.

## Acceptance criteria
- [x] `deps.rs`: add and remove dependencies with the checks of `docs/spec/mcp.md` and `docs/spec/cli.md` (no self-dependency; an edge that would close a cycle is refused with `E_CYCLE`; a missing target as the specs say); `blocked_by(ticket)` with each blocker's status.
- [x] `matyan next` per `docs/spec/cli.md`; dependency edits through `matyan update --add-dep` and the MCP `update` tool go through `deps.rs`, hooked into `edit.rs`; `next`, `show` and `get` show what blocks a ticket (the `wait:` flag over MCP, edited in `tools/next.rs`).
- [x] Cycles that form anyway, through concurrent edits on two machines, show as `cycle` conflicts in the inbox and in `show`, and clear once a dependency is removed.
- [x] `crates/matyan-engine/tests/deps.rs` and `crates/matyan-cli/tests/cli_next.rs`: a chain becomes ready step by step as blockers finish; a deleted blocker unblocks; a refused cycle; a concurrent cycle; ordering by priority.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** workflow-a.
**Owns:** `crates/matyan-engine/src/deps.rs`, `tests/deps.rs`; `crates/matyan-cli/src/cmd/next.rs`, `tests/cli_next.rs`; edits `crates/matyan-engine/src/edit.rs` and `crates/matyan-mcp/src/tools/next.rs`.
**Read:** format.md 8.9.

## Handoff
Done in merge 1111a74 (links, import, M4 workflow tests): link scan, 53 CLI-level workflow tests as an agent, three engine bug fixes; demo/m4.sh.
