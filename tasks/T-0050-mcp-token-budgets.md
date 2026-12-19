---
id: T-0050
title: MCP response token budgets
status: todo
milestone: M2
depends_on: [T-0046, T-0047, T-0048, T-0049]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Keep agent context small (brief section 6): measure typical responses and fail the build when one grows past its budget.

## Acceptance criteria
- [ ] `crates/matyan-mcp/tests/token_budget.rs` measures every example of `docs/spec/mcp.md` with the token rule and budgets of its token-budget section, and fails when one exceeds its budget; it also measures the `tools/list` result against its budget.
- [ ] A second, larger seeded project (50 tickets, descriptions around 1 KB, 10 notes each, some conflicts and claims) checks that compact responses stay within their caps.
- [ ] The test prints a table of measured sizes; the table goes into the Handoff for the M2 checkpoint.
- [ ] A response over budget is made smaller in `format.rs` (done by T-0045 by then), not by raising the budget; a budget change is proposed to the human instead.
- [ ] `scripts/check.sh` passes.

## Notes
**Lane:** mcp-a. **Owns:** `crates/matyan-mcp/tests/token_budget.rs`; may edit `crates/matyan-mcp/src/format.rs`.

## Handoff
Not started.
