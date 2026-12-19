---
id: ADR-0003
title: No daemon in v1; every process links the engine and coordinates through a file lock
status: proposed
date: 2026-12-20
tasks: [T-0005]
supersedes: []
superseded_by:
---
## Context
The brief (section 4, Runtime) says one daemon per machine serves all projects, with the CLI and the MCP servers as thin clients, so that agents on one machine coordinate instantly. It also asks Phase 1 to check whether a daemon is needed or whether file locks are enough (open question 2). Open question 9 asks how agents in separate git worktrees of one code repo find the same daemon and project.

What must hold on one machine: a claim by one agent is seen at once by every other agent; the index stays current; a crash of any process loses nothing; upgrades are simple; Windows works.

## Options
### A. One daemon per machine (the brief)
A long-lived process owns the index, the views and all writes. Clients talk to it over a Unix socket or a Windows named pipe. Pros: one writer, so no lock contention; the index is always warm; it can watch views, sync automatically and push notices to agents. Cons: an IPC protocol to specify, version and keep compatible; lifecycle work (auto-start, single instance, stale sockets, shutdown); a new client talking to an old daemon after an upgrade; named pipes on Windows; when the daemon is down, everything is down.

### B. No daemon: a shared library and a file lock
Every process (CLI, each MCP server, the TUI) links `matyan-engine`. A write takes an exclusive lock on `<state>/write.lock` while it refreshes, generates the HLC and the `seen` vector, writes the change file and ingests it into the index. SQLite in WAL mode lets readers run without the lock. Pros: no IPC and no lifecycle; the OS drops the lock when a process dies; an upgrade is a new binary; tests run the same code as production. Cons: each process checks for new files on its own; writes queue on the lock; nothing runs between commands, so no file watching, auto-sync or pushed notices.

### C. Hybrid: an optional daemon with a lock fallback
Pros: the daemon's latency when it runs. Cons: two code paths that must behave the same; most of A's cost remains.

## Decision
B. **This changes the brief's runtime decision** ("one daemon per machine"), which the brief allowed Phase 1 to question. Reasons:

- Coordination comes from shared state, not from a process. All processes of a replica share one lock, one index and one set of files. A second claim on the same machine is made after the first is visible, so it is an informed claim and is refused at once. It is never a conflict.
- A's costs are mostly new failure modes and version skew, and v1 needs none of its benefits. The brief already says a losing agent learns of it on its *next* tool call, so pushed notices are not required.
- Prior art points the same way. Beads ran a daemon for auto-sync, users reported slow starts and hours of repair work, and release 0.50 removed its daemon and RPC subsystem, about 19,700 lines ([prior-art.md](../architecture/prior-art.md), section 1 and "Avoid" item 4).
- The engine API is the seam. A daemon can be added later behind it, for view watching, auto-sync or notices, without changing the data format.

Worktrees (open question 9): every worktree of a repo resolves the same `git rev-parse --git-common-dir`, so all of them share one state directory, lock and index ([ADR-0011](0011-local-state-layout.md)). No discovery protocol is needed.

Decided by Claude under the human's fast-track delegation (2026-12-20); implementation proceeds on this basis; the human may veto.

## Consequences
- Easier: no IPC spec. The brief's Phase 2 document `daemon.md` becomes `docs/spec/runtime.md`: process model, locking, the index, sync, crash safety.
- Harder: each MCP server checks for new files before every tool call, and the cost of that check grows with the number of change files. Views in a worktree where no command runs go stale. There is no auto-sync.
- The lock is advisory on Unix and mandatory on Windows. All Matyan processes take it, so both work. It does not protect against a person running `git` by hand in the data worktree. Network file systems are not supported for the state directory.
- The brief's Runtime section needs an edit once the human approves this ADR.
- The lock rules must be written down, because Beads' worst lock bugs came from holding a lock too long ([prior-art.md](../architecture/prior-art.md), finding F7). `runtime.md` states them: the lock is held only around writing changes and updating the index, never during fetch or push or while a TUI or MCP server is idle; the lock file names its holder; a busy lock ends in a timeout error, never in empty results; a refresh costs O(new files).
- Follow-up: a test with many processes writing at once.
