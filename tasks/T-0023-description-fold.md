---
id: T-0023
title: Description fold with revisions and desc conflicts
status: todo
milestone: M1
depends_on: [T-0020, T-0022]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Description merging (format.md 8.5): three-way merge with `merge3`, the `desc` conflict, and the synthetic `revision` note that keeps the losing text, so no description edit is ever silently lost.

## Acceptance criteria
- [ ] `fold/desc.rs` implements `desc::apply` as format.md 8.5 stands when the task starts. The reference implementation's readings in `tools/refimpl/matyan_ref/fold.py` (version text from a change's causal past; always `merge3`) are proposed amendments to 8.5; if format.md and the reference still differ, stop and ask the coordinator which one is the contract.
- [ ] On overlap: a `desc` conflict with candidates (the op that produced `head`, d), and a note of kind `revision` with ID `rev:<D>`, D's HLC, the actor ID of the change that produced `head`, and the losing text as body.
- [ ] `crates/matyan-core/tests/fold_desc.rs`: sequential edits; concurrent edits of different lines both kept; overlapping edits (the later wins, revision note, conflict); base `null` while a head exists; an unknown base; three concurrent edits; clearing the text; every test over every permutation.
- [ ] The description cases in `docs/spec/testvectors/fold/` pass in a direct test.
- [ ] An `#[ignore]` test folds a ticket with 500 description edits from 3 replicas in under 200 ms in a release build (version texts are cached, not recomputed per op); the time is in the Handoff.
- [ ] `scripts/check.sh` passes.

## Notes
**Lane:** core-b. **Owns:** `crates/matyan-core/src/fold/desc.rs`, `tests/fold_desc.rs`.
Uses `merge3` (T-0020) and the hook signature written by T-0022.
**Read:** format.md 8.5, 8.7.

## Handoff
Not started.
