---
id: T-0058
title: Multi-machine sync tests with local bare repos
status: done
milestone: M3
depends_on: [T-0055, T-0056]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The brief's sync tests (section 6): several simulated machines and a bare remote, no network, proving that sync converges and that conflicts look the same on every machine.

## Acceptance criteria
- [x] `crates/matyan-engine/tests/sync_multi.rs`, using `machines.rs`: three machines make seeded random edits and sync in random order for several rounds; after final full rounds every machine has identical state (compared as canonical JSON).
- [x] Scenarios: concurrent status edits give the same `field` conflict ID everywhere; overlapping description edits give the same revision note; a double claim across machines ends with the earliest claim holding and the loser seeing its loss after sync; an edit against a delete; a dependency cycle made by two machines appears in every inbox; a partition, then healing; a machine whose clock is an hour behind converges; one an hour ahead gets the skew warning.
- [x] The core scenario also runs in `branch:` mode (two clones of a code repo, code history untouched) and in `repo:` mode.
- [x] Runs in under 90 s on CI.
- [x] `scripts/check.sh` passes on all three OSes.

## Notes
**Lane:** sync-d. **Owns:** `crates/matyan-engine/tests/sync_multi.rs`.

## Handoff
Done in merge 39e0d91 (sync): Engine::sync per runtime.md 10 for branch and repo mode, status, sync before claim, doctor git checks; 32 tests with local bare remotes (three machines syncing concurrently); demo/m3.sh. CI green on Linux, macOS and Windows.
