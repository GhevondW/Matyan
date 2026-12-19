---
id: T-0048
title: MCP next, claim, release and sync tools with engine claims
status: done
milestone: M2
depends_on: [T-0045]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
How an agent takes work: `next`, `claim` and `release` over claims with leases (format.md 8.6), and the engine claim API behind them. `sync` is registered with a clear answer until M3.

## Acceptance criteria
- [x] `crates/matyan-engine/src/claims.rs`: `claim(ticket, lease, takeover)` follows the claim table of `docs/spec/mcp.md`: it refuses without writing (`E_CLAIMED`) while someone else holds a live claim and `takeover` doesn't apply, renews this session's own claim, defaults to the project's `lease_s`, and applies the status start rule mcp.md describes; `release(ticket, force)` (`E_NOT_HOLDER` when it doesn't apply); `claims_of(actor)`.
- [x] MCP tools `next` (including `claim: true`), `claim`, `release` and `sync` per mcp.md. `sync` returns the engine's answer; for `dir:` projects and until T-0055 it is a clear message, not a crash.
- [x] `crates/matyan-engine/tests/claims.rs`: refusal while claimed, renewal, release, takeover of this agent's earlier session, expiry with the test clock.
- [x] `crates/matyan-mcp/tests/claim_tools.rs`: the examples of these tools in mcp.md reproduced byte for byte; two sessions, one claims and the other is told who holds it and for how long; `next` skips blocked and claimed tickets.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** mcp-c.
**Owns:** `crates/matyan-engine/src/claims.rs`, `crates/matyan-engine/tests/claims.rs`; `crates/matyan-mcp/src/tools/next.rs`, `src/tools/claim.rs`, `src/tools/release.rs`, `src/tools/sync.rs`, `tests/claim_tools.rs`.
Claim-loss notices, lease-expiry notices and automatic renewal are T-0062; sync before claim is T-0059.

## Handoff
Done in merge 7a8465b (matyan-mcp): 12 tools on the engine, byte-identical to the CLI's --compact, 41 tests incl. an 8-session claim race; demo/m2.sh. Follow-ups (mcp.md example fixes and token caps, compact gaps) are tracked in T-0076.
