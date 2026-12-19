---
id: T-0024
title: Claim fold with leases and claim conflicts
status: todo
milestone: M1
depends_on: [T-0022]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Claims in the fold (format.md 8.6): the earliest claim wins, renewals, expiry in HLC time, informed takeover and force release, the `lost` list and `claim` conflicts.

## Acceptance criteria
- [ ] `fold/claims.rs` implements `claims::apply` for `claim` steps 1 to 5 and `release` steps 1 to 4 of 8.6, keeping the holder (actor ID, claim op, `since`, `last_change`, `expires_ms`) and `lost`.
- [ ] A `claim` conflict is recorded only when the losing claim's change did not see `last_change`. A claim that saw the holder and still lost goes to `lost` without a conflict.
- [ ] `crates/matyan-core/tests/fold_claims.rs`: the first claim wins; a renewal moves `expires_ms` and keeps `since`; a claim after expiry (in HLC wall time) takes over; an informed takeover; an uninformed takeover loses with a conflict; release by the holder; release by another actor ignored; informed and uninformed force release; two replicas claiming concurrently end with the earliest HLC holding, whatever the order; every test over every permutation.
- [ ] The claim cases in `docs/spec/testvectors/fold/` pass in a direct test.
- [ ] `scripts/check.sh` passes.

## Notes
**Lane:** core-c. **Owns:** `crates/matyan-core/src/fold/claims.rs`, `tests/fold_claims.rs`.
"Claimed right now" is answered at query time (T-0026), not by the fold.
**Read:** format.md 8.6.

## Handoff
Not started.
