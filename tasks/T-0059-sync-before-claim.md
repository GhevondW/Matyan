---
id: T-0059
title: Sync before claim
status: done
milestone: M3
depends_on: [T-0048, T-0055]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The optional per-project `sync_before_claim` (brief section 4, format.md section 9), which shrinks the window for double claims across machines.

## Acceptance criteria
- [x] With `sync_before_claim` true, `claim` (also through `next` with `claim: true`) syncs as the sync-before-claim rules of `docs/spec/mcp.md` and runtime.md say: fetch and merge through the validity gate before deciding, push right after writing the claim, and on failure claim locally with the `sync_failed` or `sync_refused` notice and the extra response line.
- [x] `crates/matyan-engine/tests/sync_before_claim.rs`: machine A claims and pushes, then B claims: with the setting, B is refused and told A holds it; without it, both claims are written and after sync A holds the ticket with a `claim` conflict; the network-down and refused-data cases.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** sync-e. **Owns:** `crates/matyan-engine/tests/sync_before_claim.rs`; edits `crates/matyan-engine/src/claims.rs`, `crates/matyan-mcp/src/tools/claim.rs` and `src/tools/next.rs` (T-0048's, done by then).

## Handoff
Done in merge 39e0d91 (sync): Engine::sync per runtime.md 10 for branch and repo mode, status, sync before claim, doctor git checks; 32 tests with local bare remotes (three machines syncing concurrently); demo/m3.sh. CI green on Linux, macOS and Windows.
