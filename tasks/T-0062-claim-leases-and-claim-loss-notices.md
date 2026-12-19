---
id: T-0062
title: Claim leases, takeover and claim-loss notices
status: done
milestone: M4
depends_on: [T-0060]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Claims that behave well across machines with manual sync (brief section 4, format.md 8.6): leases that run out, renewals, informed takeover and force release, and an agent that is told at once when it lost a claim.

## Acceptance criteria
- [x] `claims.rs`: informed takeover and force release (8.6) for humans and for this agent's earlier sessions; leases that run out at query time; `claims::augment` adds the automatic renewal of `docs/spec/mcp.md` to the holder's own writes when less than half the lease is left.
- [x] `notices/claims.rs`: `claim_lost` after a refresh or sync shows that another actor now holds a ticket this session held (an earlier claim arrived, a takeover, a force release); `lease_expired` when the lease ran out with no successor; `changed` when another actor changes a ticket this session holds. Each is sent once, in the formats of mcp.md.
- [x] MCP `claim` and `release` support takeover and force per mcp.md; `matyan claim` and `matyan release` (with force) per `docs/spec/cli.md`.
- [x] Tests: `crates/matyan-engine/tests/claims_lease.rs` (expiry with the test clock, renewal, automatic renewal, takeover, force); `crates/matyan-mcp/tests/claim_notices.rs` (an earlier claim from another replica arrives as a change file and the notice appears exactly once; `changed` after a human edit); `crates/matyan-cli/tests/cli_claims.rs`.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** workflow-b.
**Owns:** `crates/matyan-engine/tests/claims_lease.rs`; `crates/matyan-mcp/src/notices/claims.rs`, `tests/claim_notices.rs`; `crates/matyan-cli/src/cmd/claim.rs`, `tests/cli_claims.rs`; edits `crates/matyan-engine/src/claims.rs`, `crates/matyan-mcp/src/tools/claim.rs` and `src/tools/release.rs`.

## Handoff
Done in merge 1111a74 (links, import, M4 workflow tests): link scan, 53 CLI-level workflow tests as an agent, three engine bug fixes; demo/m4.sh.
