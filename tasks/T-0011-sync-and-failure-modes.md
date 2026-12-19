---
id: T-0011
title: Detail the sync procedure, validity gate and failure modes
status: todo
milestone: P1
depends_on: [T-0005, T-0006, T-0009]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Turn the brief's five-step sync into a precise procedure, add the validity gate (R2 in `docs/architecture/clarifications.md`), and list what can go wrong at each step.

## Acceptance criteria
- [ ] The procedure for both data locations: commit the pending ops, fetch, merge, push (retry on rejection), refold; which git commands are used, and why the `git` CLI is used for network operations.
- [ ] Validity gate: ops are validated before commit and before push, and fetched data before it is folded. Options for invalid data are compared (refuse the whole project, or set aside the invalid ops and open the rest read-only), with what is reported and how the user recovers.
- [ ] Status reporting: local ops not yet pushed, remote changes available, last fetch time, and how each is computed cheaply.
- [ ] Failure modes and recovery: a crash at each step, a push rejected again and again, the network down, an authentication prompt, a remote that was force-pushed or rewritten, a corrupt or invalid op file, an unknown format version, a full disk, two daemons on one machine.
- [ ] The sync section of `docs/architecture/ARCHITECTURE.md` is written, plus a proposed ADR for each decision.

## Notes

## Handoff
Not started.
