---
id: T-0047
title: MCP write tools create, update and comment
status: done
milestone: M2
depends_on: [T-0045]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The tools agents use to record work: `create` (with `discovered_from`), `update` and `comment`.

## Acceptance criteria
- [x] `tools/create.rs`, `tools/update.rs` and `tools/comment.rs` implement the parameters, output and errors of those tools in `docs/spec/mcp.md`, each call written as one change.
- [x] `update` chooses the description base as mcp.md says (so an agent's edit against a moved head merges instead of overwriting), supports the appending and in-place edit forms, and the stale-write guards of mcp.md.
- [x] Writes are refused in an untrusted project (`E_UNTRUSTED` and the `untrusted` notice).
- [x] `crates/matyan-mcp/tests/write_tools.rs`: the examples of the three tools in mcp.md reproduced byte for byte; the `discovered_from` link; a description update against a moved head merges; invalid values give `E_ARG`, never a crash; refusal when untrusted.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** mcp-b. **Owns:** `crates/matyan-mcp/src/tools/create.rs`, `src/tools/update.rs`, `src/tools/comment.rs`, `tests/write_tools.rs`.
Conflict resolution through `update` is T-0065, human-only and status rules T-0066, automatic lease renewal T-0062 (all M4).

## Handoff
Done in merge 7a8465b (matyan-mcp): 12 tools on the engine, byte-identical to the CLI's --compact, 41 tests incl. an 8-session claim race; demo/m2.sh. Follow-ups (mcp.md example fixes and token caps, compact gaps) are tracked in T-0076.
