---
id: T-0022
title: Fold skeleton with causality, LWW fields, sets and notes
status: done
milestone: M1
depends_on: [T-0021]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The frame of the fold (total order, causality, the complete state types) and its simplest rules (existence, last-writer-wins with `field` conflicts, add-wins sets, notes), with hooks for the remaining rules so that T-0023 to T-0026 can run in parallel.

## Acceptance criteria
- [x] `state.rs` defines the complete ticket and project state of section 8: existence and `created`, LWW fields with winning op IDs, sets, notes including synthetic `revision` notes, description text, head and versions, claim holder and `lost`, conflicts with every field of 8.7, config, asks and answers. Its JSON form equals the expected-state format of `docs/spec/testvectors/`. Later tasks don't edit `state.rs`.
- [x] `causal.rs`: the total order key of section 6; `saw(b, a)`; `observed(y, x)`, including order within one change; and `seen_vector(held, own_replica, touched_tickets)` for writers, which includes at least every replica section 6 requires.
- [x] `fold/mod.rs`: `fold(changes)`, `fold_ticket(id, changes)` and `fold_project(changes)`. The fold sorts its input, so input order never matters. It calls `desc::apply`, `claims::apply`, `conflicts::finish` and `project::apply`; this task writes their signatures, documented, as stubs in those four files.
- [x] `fold/lww.rs` (8.2 with `field` conflicts), `fold/sets.rs` (8.3), `fold/notes.rs` (8.4), existence (8.1).
- [x] `crates/matyan-core/tests/fold_basic.rs`: LWW across replicas; equal concurrent values give no conflict; two `set`s in one change give no conflict; concurrent add and remove (add wins); remove of an add the writer saw; add and remove in one change, both orders; note order; ops that sort before `create`; each test run over every permutation of its changes.
- [x] The LWW, set and note cases in `docs/spec/testvectors/fold/` pass in a direct test.
- [x] An `#[ignore]` test folds 100,000 changes over 1,000 tickets in under 2 s in a release build; the time is in the Handoff.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** core-a.
**Owns:** in `crates/matyan-core/`: `src/state.rs`, `src/causal.rs`, `src/fold/mod.rs`, `src/fold/lww.rs`, `src/fold/sets.rs`, `src/fold/notes.rs`, `tests/fold_basic.rs`. It writes only the hook stubs in `src/fold/desc.rs`, `claims.rs`, `conflicts.rs` and `project.rs`, which then belong to T-0023 to T-0026.
**Read:** format.md 6, 8.1 to 8.4, 8.7; `tools/refimpl/matyan_ref/fold.py` and `causality.py`.

## Handoff
Done in merge 8e73091 (matyan-core): canonical JSON, HLC, model and validation aligned with the vectors; the fold, merge3, causality, queries and state dump ported from tools/refimpl. Every golden vector passes; 512 property-test histories; byte-identical dumps against the reference on 400 histories.
