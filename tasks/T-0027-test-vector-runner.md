---
id: T-0027
title: Golden test-vector runner
status: done
milestone: M1
depends_on: [T-0023, T-0024, T-0025, T-0026]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Run every golden vector of `docs/spec/testvectors/` against the Rust fold and validator, in many orders, in CI on all three OSes (brief section 6).

## Acceptance criteria
- [x] `crates/matyan-core/tests/vectors.rs` finds every vector under `docs/spec/testvectors/` (today `canonical/`, `change-id/`, `hlc/`, `merge3/`, `validation/`, `fold/` and `query/`; new directories are picked up or make the test fail) (located from `CARGO_MANIFEST_DIR`), validates its change files, folds them in every order the vector lists plus 20 seeded shuffles, and compares the result with the expected state.
- [x] Validity vectors: files expected to be invalid are rejected with the expected reason class, the others accepted.
- [x] `query/` vectors (ready work, inbox, cycles) are checked with `derived.rs`.
- [x] A failure prints the vector's path, the order used and a readable diff of expected against actual.
- [x] The test fails when it finds no vector (it must never pass by testing nothing) and prints how many ran.
- [x] Files are read as bytes; with the `.gitattributes` of T-0016 the test passes on Windows too.
- [x] `scripts/check.sh` passes and CI is green on the three OSes.

## Notes
**Lane:** core-a. **Owns:** `crates/matyan-core/tests/vectors.rs`.
The vector layout is described in `docs/spec/testvectors/`. When a vector and the Rust code disagree, find out which is wrong (compare with `tools/refimpl/`) and record it in the Handoff; vectors are spec files and change only with the human's approval.

## Handoff
Done in merge 8e73091 (matyan-core): canonical JSON, HLC, model and validation aligned with the vectors; the fold, merge3, causality, queries and state dump ported from tools/refimpl. Every golden vector passes; 512 property-test histories; byte-identical dumps against the reference on 400 histories.
