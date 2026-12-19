---
id: T-0019
title: Hybrid logical clock and change file names
status: done
milestone: M1
depends_on: [T-0017]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The HLC of format.md section 5 (type, text form, order, generation) and the time-derived parts of change file names (section 3), without a date crate.

## Acceptance criteria
- [x] `Hlc { wall_ms, counter }`, ordered by wall then counter. `Display` and `FromStr` for the text form of section 5; parsing rejects everything else (missing or extra millisecond digits, an offset other than `Z`, a counter with leading zeros, dates or counters out of range).
- [x] `Hlc::next(last: Option<Hlc>, now_ms) -> Hlc` implements the generation rule of section 5, including the counter at 2^32 − 1.
- [x] Conversion between milliseconds and UTC date and time is the crate's own code (days-from-civil), tested at the epoch, 2000-02-29, 2026-12-20T00:01:12.004Z, 9999-12-31T23:59:59.999Z and just outside both bounds.
- [x] `file_name(hlc, change_id)` gives `<YYYYMMDD>T<HHMMSSmmm>Z-<counter>-<id>.json`, `month_dir(hlc)` gives `YYYY-MM`, and `parse_file_name` rejects malformed names (section 3).
- [x] `far_ahead(hlc, now_ms)` is true more than 10 minutes ahead (section 5's warning). Core never reads a clock; callers pass `now_ms`.
- [x] The cases in `docs/spec/testvectors/hlc/` pass in a direct test.
- [x] Tests: the unit cases above; proptest that the text form round-trips and that `Hlc` order equals `(wall_ms, counter)` order, including a case where text order would be wrong (`/10` against `/9`).
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** core-b. **Owns:** `crates/matyan-core/src/hlc.rs`.
**Dependencies:** std only, dev `proptest`.
**Read:** format.md 3, 5; `tools/refimpl/matyan_ref/hlc.py`.

## Handoff
Done in merge 8e73091 (matyan-core): canonical JSON, HLC, model and validation aligned with the vectors; the fold, merge3, causality, queries and state dump ported from tools/refimpl. Every golden vector passes; 512 property-test histories; byte-identical dumps against the reference on 400 histories.
