---
id: T-0005
title: Decide the process model and worktree discovery
status: todo
milestone: P1
depends_on: [T-0002, T-0003]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Open questions 2 and 9. Decide whether one daemon per machine is needed or whether file locks are enough, and how agents in separate git worktrees of the same code repo find the same daemon and project.

## Acceptance criteria
- [ ] Options compared: a daemon per machine; no daemon (file locks, each process folds for itself, maybe a shared index); a hybrid (the daemon is optional, with a lock-based fallback). Each is judged on claim latency between agents on one machine, index freshness, behaviour after a crash, startup and upgrades, Windows support and complexity.
- [ ] Who owns the SQLite index and the generated views, and how they stay current.
- [ ] If a daemon is chosen, its lifecycle: auto-start, where the socket or named pipe lives, the single-instance guarantee, a client and daemon of different versions, shutdown.
- [ ] Worktree discovery: how a client in any worktree resolves the project (manifest walk-up, `git rev-parse --git-common-dir`, the hidden worktree of the data branch) and reaches the one daemon.
- [ ] Proposed ADR(s); the runtime section of `docs/architecture/ARCHITECTURE.md` is written.
- [ ] Any challenge to a brief decision in this area is stated with reasons.

## Notes

## Handoff
Not started.
