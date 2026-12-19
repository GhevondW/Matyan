---
id: T-0028
title: Convergence property tests under shuffles and partitions
status: done
milestone: M1
depends_on: [T-0023, T-0024, T-0025, T-0026]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Prove the CRDT properties the brief requires (sections 4 and 6): replicas that hold the same changes reach the same state, whatever order the changes arrived in and however the replicas were partitioned.

## Acceptance criteria
- [x] `crates/matyan-core/tests/gen/mod.rs` simulates 2 to 5 replicas. Each writes changes the way a real writer does (HLC generation of section 5 with clocks that drift and jump back; `seen` built by the rule of section 6, sometimes with extra replicas), with random ops of every type over 1 to 4 tickets: sets, adds and removes of seen elements, descriptions with real bases, notes, claims and releases with leases, deletes and undeletes, resolves of conflicts the writer can see, config, asks and answers. Sync events copy everything one replica holds into another.
- [x] `crates/matyan-core/tests/convergence.rs` checks: the fold of the union is identical over 20 permutations; after a final full exchange every replica's fold is identical; `fold_ticket` equals the matching part of `fold`; conflict IDs and `resolved_by` agree everywhere.
- [x] Partitions: replicas split into groups that sync only inside the group for a while, then heal; the state is identical after healing.
- [x] The default case count finishes in under 60 s in a debug build on CI; `PROPTEST_CASES` raises it; the proptest regression file is committed.
- [x] `MATYAN_DUMP_VECTOR=<dir>` writes a failing or sampled case in the vector format, so it can be checked against `tools/refimpl/` (differential testing).
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** core-b. **Owns:** `crates/matyan-core/tests/convergence.rs`, `tests/gen/mod.rs`, `tests/convergence.proptest-regressions`.
**Dependencies:** dev `proptest`.
`tools/refimpl/matyan_ref/sim.py` is a small simulator of the same kind and a useful model.

## Handoff
Done in merge 8e73091 (matyan-core): canonical JSON, HLC, model and validation aligned with the vectors; the fold, merge3, causality, queries and state dump ported from tools/refimpl. Every golden vector passes; 512 property-test histories; byte-identical dumps against the reference on 400 histories.
