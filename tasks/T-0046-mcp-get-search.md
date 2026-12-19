---
id: T-0046
title: MCP read tools get and search
status: done
milestone: M2
depends_on: [T-0045]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The two pure read tools: `get` (a ticket, a conflict or an ask) and `search`.

## Acceptance criteria
- [x] `tools/get.rs` and `tools/search.rs` implement the parameters, compact and full output, and errors of the `get` and `search` tools in `docs/spec/mcp.md`, through the engine read API and `format.rs`.
- [x] `get` accepts ticket IDs, prefixes and aliases, conflict IDs and ask IDs; an ambiguous prefix gives `E_AMBIGUOUS` listing the candidates. Reading a ticket records its description head as this session's base, as mcp.md requires.
- [x] `crates/matyan-mcp/tests/read_tools.rs`: the examples of both tools in mcp.md reproduced byte for byte from `example_project.rs`; not found and ambiguous IDs; deleted tickets; no field mcp.md doesn't list.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** mcp-a. **Owns:** `crates/matyan-mcp/src/tools/get.rs`, `src/tools/search.rs`, `tests/read_tools.rs`.

## Handoff
Done in merge 7a8465b (matyan-mcp): 12 tools on the engine, byte-identical to the CLI's --compact, 41 tests incl. an 8-session claim race; demo/m2.sh. Follow-ups (mcp.md example fixes and token caps, compact gaps) are tracked in T-0076.
