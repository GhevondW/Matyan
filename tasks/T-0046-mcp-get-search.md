---
id: T-0046
title: MCP read tools get and search
status: todo
milestone: M2
depends_on: [T-0045]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The two pure read tools: `get` (a ticket, a conflict or an ask) and `search`.

## Acceptance criteria
- [ ] `tools/get.rs` and `tools/search.rs` implement the parameters, compact and full output, and errors of the `get` and `search` tools in `docs/spec/mcp.md`, through the engine read API and `format.rs`.
- [ ] `get` accepts ticket IDs, prefixes and aliases, conflict IDs and ask IDs; an ambiguous prefix gives `E_AMBIGUOUS` listing the candidates. Reading a ticket records its description head as this session's base, as mcp.md requires.
- [ ] `crates/matyan-mcp/tests/read_tools.rs`: the examples of both tools in mcp.md reproduced byte for byte from `example_project.rs`; not found and ambiguous IDs; deleted tickets; no field mcp.md doesn't list.
- [ ] `scripts/check.sh` passes.

## Notes
**Lane:** mcp-a. **Owns:** `crates/matyan-mcp/src/tools/get.rs`, `src/tools/search.rs`, `tests/read_tools.rs`.

## Handoff
Not started.
