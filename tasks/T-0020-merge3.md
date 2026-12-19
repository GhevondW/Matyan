---
id: T-0020
title: Line-based three-way merge
status: done
milestone: M1
depends_on: [T-0017]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The deterministic line-based `merge3` of format.md section 8.5, used by the description fold. It must reproduce the spec's fixed LCS exactly: another, equally long LCS gives different merged text and breaks convergence between implementations.

## Acceptance criteria
- [x] `merge3::lines` splits as 8.5 says: lines keep their `\n`, trailing text without `\n` is a line, `""` has no lines, `\r` is an ordinary character.
- [x] `matches(a, b)` implements the table and walk of 8.5 verbatim, including the tie-break `L[i+1][j] >= L[i][j+1]`.
- [x] `merge3(base, ours, theirs) -> (String, bool)` implements the pseudocode verbatim.
- [x] Memory is bounded for every input within the 65,536-byte limit of section 7. A 64 KiB text of one-character lines needs 2^32 table cells; follow the bound format.md gives by then, or stop and raise it with the coordinator before choosing one.
- [x] Unit tests: identical inputs; only ours changed; only theirs changed; both made the same change; overlapping edits (theirs wins, overlap reported); inserts at the start and at the end; empty base; one side without a final newline; one side deletes a line the other edits; CRLF lines; every case in `docs/spec/testvectors/merge3/`.
- [x] Proptest: `merge3(b, b, t) == (t, false)`, `merge3(b, o, b) == (o, false)`, `merge3(b, x, x) == (x, false)`.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** core-c. **Owns:** `crates/matyan-core/src/merge3.rs`.
**Dependencies:** std only, dev `proptest`.
Trimming a common prefix is safe (the walk matches equal leading lines first). Trimming a common suffix is not equivalent in general, so don't.
**Read:** format.md 8.5; `tools/refimpl/matyan_ref/merge3.py`.

## Handoff
Done in merge 8e73091 (matyan-core): canonical JSON, HLC, model and validation aligned with the vectors; the fold, merge3, causality, queries and state dump ported from tools/refimpl. Every golden vector passes; 512 property-test histories; byte-identical dumps against the reference on 400 histories.
