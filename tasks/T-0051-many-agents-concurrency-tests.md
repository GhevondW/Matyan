---
id: T-0051
title: Many agents on one machine concurrency tests
status: done
milestone: M2
depends_on: [T-0048]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Prove D3's claim: processes on one machine coordinate through the write lock and the shared index, with no lost writes and no double claims, and with no daemon.

## Acceptance criteria
- [x] `crates/matyan-cli/tests/mcp_multi_agent.rs`: 8 `matyan mcp` processes with distinct sessions on one project call `claim` on the same ticket at the same moment; exactly one succeeds, the others get `E_CLAIMED` naming the holder, and the ticket has exactly one holder and nothing in `lost`.
- [x] `crates/matyan-engine/tests/concurrency.rs`: 8 processes (the test runs its own executable again) write 200 changes each at once. All 1,600 files exist, none is invalid or partial; HLCs are unique and increasing for the shared replica; `seen` never names the replica itself; the index equals a rebuild from the files; readers running meanwhile never fail.
- [x] Both pass on the three OSes in CI within 60 s.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** test. **Owns:** `crates/matyan-cli/tests/mcp_multi_agent.rs`, `crates/matyan-engine/tests/concurrency.rs`.
**Read:** D3; `docs/spec/runtime.md` (locking).

## Handoff
Done in merge 7a8465b (matyan-mcp): 12 tools on the engine, byte-identical to the CLI's --compact, 41 tests incl. an 8-session claim race; demo/m2.sh. Follow-ups (mcp.md example fixes and token caps, compact gaps) are tracked in T-0076.
