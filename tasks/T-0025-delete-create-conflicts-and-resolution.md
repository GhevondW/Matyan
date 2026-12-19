---
id: T-0025
title: Delete and create conflicts and conflict resolution
status: done
milestone: M1
depends_on: [T-0022]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The remaining conflict kinds and how every conflict is resolved (format.md 8.7), so that every replica lists the same conflicts with the same IDs and the same `resolved_by` (requirement R1, D8).

## Acceptance criteria
- [x] `fold/conflicts.rs` implements `conflicts::finish`, which runs after a ticket's ops are applied: `delete` conflicts (each `set deleted = true` op against the concurrent changes with other ops on the ticket, one candidate per change), `create` conflicts (concurrent `create` ops), conflict IDs through `hash::conflict_id`, `result`, explicit resolution (the first `resolve` op naming the ID) and implicit resolution by a later informed write of the right kind, filling `resolved_by`.
- [x] Candidate order and `result` for `delete` and `create` follow format.md, or the reading in `tools/refimpl/matyan_ref/fold.py` where format.md is still silent (record which in the Handoff).
- [x] `crates/matyan-core/tests/fold_conflicts.rs`: an edit against a concurrent delete; a claim against a concurrent delete; a delete that saw the edits (no conflict); a concurrent `set deleted = false` doesn't count; an ID collision; explicit resolve; implicit resolve of `field` and `delete` (and of `desc` and `claim`, with conflicts built directly until T-0023 and T-0024 land); a write that missed one candidate doesn't resolve; a `resolve` naming an unknown ID changes nothing; IDs stable over permutations.
- [x] The conflict and resolution cases in `docs/spec/testvectors/fold/` pass in a direct test.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** core-d. **Owns:** `crates/matyan-core/src/fold/conflicts.rs`, `tests/fold_conflicts.rs`.
Conflicts recorded by `lww.rs`, `desc.rs` and `claims.rs` arrive through the state types of T-0022. Cycle conflicts are derived at query time (T-0026).
**Read:** format.md 8.7.

## Handoff
Done in merge 8e73091 (matyan-core): canonical JSON, HLC, model and validation aligned with the vectors; the fold, merge3, causality, queries and state dump ported from tools/refimpl. Every golden vector passes; 512 property-test histories; byte-identical dumps against the reference on 400 histories.
