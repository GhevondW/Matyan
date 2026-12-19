---
id: T-0065
title: Conflict review and resolution via CLI and MCP
status: done
milestone: M4
depends_on: [T-0060]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Requirement R1 (`docs/architecture/clarifications.md`) and D8: a human or an agent fixes a conflict by choosing the state they want; the fix is written as new ops plus a `resolve` op, so every machine converges on it.

## Acceptance criteria
- [x] `resolve.rs`: for a conflict ID, every choice of the conflict-resolution rules of `docs/spec/mcp.md` (keep, dismiss, ours, theirs, pick, edit, and split for `create` collisions), each written as one change with the needed ops and one `resolve` op per conflict; "ours" and "theirs" as mcp.md defines them; `E_CHOICE` and `E_NOT_RESOLVABLE` where they apply; an already resolved conflict is skipped and reported, not an error.
- [x] `matyan conflicts` and `matyan resolve` per `docs/spec/cli.md`, and the conflict flags of `matyan update`; the MCP `update` tool resolves conflicts as mcp.md says (D21).
- [x] Tests: `crates/matyan-engine/tests/resolve.rs` covers every conflict kind and every choice, and with `machines.rs` checks that after a sync the second machine sees the conflict resolved and the chosen state; `crates/matyan-cli/tests/cli_resolve.rs`; `crates/matyan-mcp/tests/resolve_tool.rs` with the resolution examples of mcp.md.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** workflow-e.
**Owns:** `crates/matyan-engine/src/resolve.rs`, `tests/resolve.rs`; `crates/matyan-cli/src/cmd/conflicts.rs`, `src/cmd/resolve.rs`, `tests/cli_resolve.rs`; `crates/matyan-mcp/tests/resolve_tool.rs`; edits `crates/matyan-mcp/src/tools/update.rs` and `crates/matyan-cli/src/cmd/update.rs`.
**Read:** format.md 8.7; `docs/spec/ui.md` (the TUI uses the same engine calls in T-0074).

## Handoff
Done in merge 1111a74 (links, import, M4 workflow tests): link scan, 53 CLI-level workflow tests as an agent, three engine bug fixes; demo/m4.sh.
