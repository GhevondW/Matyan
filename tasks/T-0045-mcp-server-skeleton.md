---
id: T-0045
title: MCP server skeleton, actor identity and notices
status: done
milestone: M2
depends_on: [T-0044]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
`matyan mcp`: the stdio MCP server (rmcp, D19) that each agent session runs, with the agent's identity (D21), notices in front of responses, the shared line formats, and all 12 tools registered, so that the tool tasks can fill them in parallel.

## Acceptance criteria
- [x] `server.rs`: rmcp stdio server with the capabilities, resource and instructions text of `docs/spec/mcp.md`; tool calls handled one at a time; tool errors as results with `isError: true` and JSON-RPC errors only for protocol faults; exits at end of input without releasing claims. `crates/matyan-cli/src/cmd/mcp.rs` starts it.
- [x] `identity.rs`: the actor identity rules of mcp.md (environment overrides, `clientInfo.name`, cleaning to the actor-name rules of format.md 4.2, the random session per process).
- [x] The project is found as mcp.md says and refreshed before every tool call, including hand-edited views written as this session's actor; "no project" and "invalid data" are tool errors with the reasons (fail closed).
- [x] `notices/mod.rs`: every notice kind of mcp.md with its exact line format, event and state semantics, order, the per-response limit, and "delivered once". Sources in this task: `notices/trust.rs` (`untrusted`), `notices/conflicts.rs` (`conflict`), `notices/views.rs` (`view_rejected`); `claims.rs`, `answers.rs` and `sync.rs` under `notices/` stay stubs for T-0062, T-0064 and T-0057.
- [x] `errors.rs` maps engine errors to the error codes of mcp.md. `format.rs` implements the shared tokens, line formats and response layout of mcp.md, and the compact and `detail: "full"` forms.
- [x] `tools/mod.rs` registers the 12 tools of D21 with the names, descriptions and input schemas of mcp.md; each dispatches to `tools/<name>.rs`, which answers "not implemented yet" until its task lands.
- [x] `crates/matyan-mcp/tests/common/example_project.rs` builds the example project of mcp.md's tool sections (fixed clock, IDs and sessions), so the tool tasks can reproduce mcp.md's examples exactly; `tests/common/client.rs` is an in-process client.
- [x] `crates/matyan-mcp/tests/protocol.rs`: initialize; `tools/list` returns 12 tools whose schemas match mcp.md; the `untrusted` notice; the error outside any project; a malformed request. `crates/matyan-cli/tests/mcp_stdio.rs` does the same handshake against the real `matyan mcp` process.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** mcp.
**Owns:** in `crates/matyan-mcp/`: `src/server.rs`, `src/identity.rs`, `src/errors.rs`, `src/format.rs`, `src/notices/mod.rs`, `src/notices/trust.rs`, `src/notices/conflicts.rs`, `src/notices/views.rs`, `src/tools/mod.rs`, `tests/protocol.rs`, `tests/common/client.rs`, `tests/common/example_project.rs`; in `crates/matyan-cli/`: `src/cmd/mcp.rs`, `tests/mcp_stdio.rs`.
**Read:** `docs/spec/mcp.md` (all of it); D17, D19, D21.

## Handoff
Done in merge 7a8465b (matyan-mcp): 12 tools on the engine, byte-identical to the CLI's --compact, 41 tests incl. an 8-session claim race; demo/m2.sh. Follow-ups (mcp.md example fixes and token caps, compact gaps) are tracked in T-0076.
