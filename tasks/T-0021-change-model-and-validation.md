---
id: T-0021
title: Change model, parsing and validation
status: done
milestone: M1
depends_on: [T-0018, T-0019]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Typed changes and ops (format.md sections 4.2 and 7) and the complete validity check of 4.3 and 10, with a reason for every failure. This is the core of the validity gate (D9): writers, sync and `matyan doctor` all call it.

## Acceptance criteria
- [x] `model.rs`: `TicketId`, `ChangeId`, `OpId`, `ReplicaId`, `Name`, `ActorKind`, `Actor` with `actor_id()` (4.2), the 12 op types of section 7 as an enum, and `Change`. Unknown keys in the change, the actor and each op are kept, so nothing is lost when a client reads and passes on data.
- [x] `validate::parse_change(rel_path, bytes) -> Result<ValidChange, Invalid>` checks every rule of 4.2, 4.3, the `seen` rules of section 6, and section 7: canonical bytes, the ID in the name, the month directory and timestamp against `hlc`, `v` (an unsupported `v` is its own reason, sections 10 and 11), replica and actor rules, `seen`, 1 to 1000 ops, every value rule, at most one `create` and one `desc` per ticket per change, unknown op types.
- [x] `Invalid` names the rule broken and where (key path, op index) in a form `matyan doctor` can print.
- [x] `ChangeDraft::build(...)` turns typed ops plus HLC, replica, actor and `seen` into canonical bytes, change ID and relative path; the result always passes `parse_change`.
- [x] Character counts and classes follow format.md exactly (characters against bytes, whitespace, control characters). Where format.md is still ambiguous, follow `tools/refimpl/matyan_ref/change.py` and record the reading in the Handoff.
- [x] `crates/matyan-core/tests/validate.rs`: an accepting and a rejecting test per rule; every case in `docs/spec/testvectors/validation/`; a draft round trip.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** core-a. **Owns:** `crates/matyan-core/src/model.rs`, `src/validate.rs`, `tests/validate.rs`.
**Dependencies:** `serde_json`; nothing new.
**Read:** format.md 4, 6, 7, 10, 11.

## Handoff
Done in merge 8e73091 (matyan-core): canonical JSON, HLC, model and validation aligned with the vectors; the fold, merge3, causality, queries and state dump ported from tools/refimpl. Every golden vector passes; 512 property-test histories; byte-identical dumps against the reference on 400 histories.
