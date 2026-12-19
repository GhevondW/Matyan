---
id: T-0005
title: Decide the process model and worktree discovery
status: done
milestone: P1
depends_on: [T-0002, T-0003]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Open questions 2 and 9. Decide whether one daemon per machine is needed or whether file locks are enough, and how agents in separate git worktrees of the same code repo find the same daemon and project.

## Acceptance criteria
- [x] Options compared: a daemon per machine; no daemon (file locks, each process folds for itself, maybe a shared index); a hybrid (the daemon is optional, with a lock-based fallback). Each is judged on claim latency between agents on one machine, index freshness, behaviour after a crash, startup and upgrades, Windows support and complexity.
- [x] Who owns the SQLite index and the generated views, and how they stay current.
- [x] If a daemon is chosen, its lifecycle: auto-start, where the socket or named pipe lives, the single-instance guarantee, a client and daemon of different versions, shutdown.
- [x] Worktree discovery: how a client in any worktree resolves the project (manifest walk-up, `git rev-parse --git-common-dir`, the hidden worktree of the data branch) and reaches the one daemon.
- [x] Proposed ADR(s); the runtime section of `docs/architecture/ARCHITECTURE.md` is written.
- [x] Any challenge to a brief decision in this area is stated with reasons.

## Notes

## Handoff
Done under the fast track (the human's instruction, 2026-12-20, see `docs/architecture/clarifications.md`): the decisions are ADRs in `docs/adr/` and the details are in `docs/spec/`. The Phase 1 gate was waived by the human. Covered by ADR-0003, ADR-0016, runtime.md.
