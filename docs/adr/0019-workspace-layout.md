---
id: ADR-0019
title: A Cargo workspace of eight crates around a pure core
status: accepted
date: 2026-12-20
tasks: [T-0004]
supersedes: []
superseded_by:
---
## Context
Matyan ships one binary ([ADR-0001](0001-rust-and-toolchain.md)) with three faces: the CLI, the MCP server and the TUI. All of them use the same engine ([ADR-0003](0003-no-daemon-in-v1.md)). The fold must be pure and testable without IO, because convergence is proven by property tests and golden test vectors. Several agents implement in parallel, so the code needs clear boundaries.

## Options
### A. One crate
Pros: the simplest start. Cons: nothing keeps IO out of the fold; slower incremental builds; parallel work collides in the same files.

### B. A workspace of focused crates around a pure core
Pros: the compiler enforces the boundaries; crates build and test separately; each agent can own a crate. Cons: some boilerplate; the APIs between crates must be designed.

### C. Many small crates (one per op type or feature)
Cons: overhead without a matching gain.

## Decision
B, with these crates under `crates/`:

| Crate | Responsibility | Depends on |
|---|---|---|
| `matyan-core` | Model types, canonical JSON and hashing, HLC, change validation, the fold, `merge3`, conflicts. No IO. Property tests and the test-vector runner. | none |
| `matyan-store` | Manifest parsing and discovery, data locations, state directories, the replica ID, atomic change-file IO, scanning, the write lock, the trust store. | core |
| `matyan-index` | The SQLite index: ingest, per-ticket refold, queries (list, get, search, next, inbox, conflicts), rebuild. | core |
| `matyan-git` | The `git` CLI wrapper: plumbing commits and union merges with a private index, the bare data-repo clone, fetch, the gate's diffs, push with retry, status. | none |
| `matyan-engine` | The API every client uses: open and init, refresh, all writes, queries, sync with the validity gate, views, `human_only` checks, claim-loss notices. | core, store, index, git |
| `matyan-mcp` | The stdio MCP server, over the engine. | engine |
| `matyan-tui` | The terminal UI (`matyan ui`): board, ticket detail, inbox, conflict review, sync. | core, store, engine |
| `matyan-cli` | The `matyan` binary: the CLI, and the entry points of `matyan ui` and `matyan mcp`. | engine, mcp, tui |

Rules:
- `matyan-core` does no IO. The clock and randomness are passed in.
- Only `matyan-git` runs git. The only other processes are the user's `$EDITOR` (CLI and TUI), `hostname` (store, for the machine name) and `date +%z` (CLI and TUI, for the local UTC offset, since the workspace forbids `unsafe` and has no time-zone dependency).
- The engine API is synchronous. Only `matyan-mcp` uses an async runtime (`tokio`, required by `rmcp`).
- `matyan-index` receives parsed changes from its caller, so it does not need `matyan-store`.

Decided by Claude under the human's fast-track delegation (2026-12-20), and accepted by the human on 2026-12-20 ("approve nex steps continue"; [clarifications.md](../architecture/clarifications.md)).

## Consequences
- Easier: `matyan-core` can be reused by a second binary or a WebAssembly build; agents can work on separate crates at once.
- Harder: the engine API is the main contract between crates and needs care; changing it touches every client.
- Follow-up: CI runs each crate's tests. The TUI was planned inside `matyan-cli` and moved into its own crate, `matyan-tui`, during M6, which makes eight crates.
