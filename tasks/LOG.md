# Session log

Newest entry first. One entry per session and per checkpoint: date, what was done, decisions made, next step.

## 2026-12-20: approvals, cleanup, lab checks

**Done**
- The human approved the next steps ("approve nex steps continue"; clarifications.md): ADR-0002 to ADR-0021 accepted, specs and plan out of draft, milestones M2–M6 accepted. ADR-0019 corrected first (eight crates, `matyan-tui`, which processes each crate starts).
- The brief edited to match the accepted ADRs (no daemon, tie-break, plumbing, MCP and CLI, `runtime.md`), with a note pointing to the original (94aa4a6).
- Cleanup: the 11 merged agent worktrees and their branches removed (28 GB).
- mt-evrxe: ssh `BatchMode` and GitHub fetches by SHA-256 object ID checked in the lab (runtime.md section 18). GitHub serves fetches by object ID; the fetch-by-ref rule keeps its own reasons.
- New tickets: mt-k4b7m (release), mt-bkqtp (musl and aarch64 CI), mt-tcc7y (benchmarks), mt-ryeer (platform tests), worked by parallel agents.

**Next**
- Merge the agents' work, run CI, cut v0.1.0.

## 2026-12-20: M2–M6 checkpoints; Matyan tracks itself

**Done**
- M2 MCP server (12 tools, byte-identical to the CLI's compact output, token budgets tested), M3 sync (branch and repo mode, validity gate, three-machine tests), M4 agent workflow (link scan, 53 workflow tests as an agent), M5 import, M6 TUI (board, detail, inbox, conflict review), and the integration polish (T-0076). 498 tests; CI green on Linux, macOS and Windows; demos `demo/m0.sh`–`demo/m6.sh` pass.
- Docs follow the code: runtime.md, cli.md, mcp.md, ui.md, ADRs, ARCHITECTURE.md, README with install and quick start.
- T-0070: this repository is connected to Matyan (`.matyan.toml`, branch `matyan-data`, prefix `mt`); the 76 task files were imported with T-ID aliases; commit trailers linked; `.mcp.json` registers `matyan mcp`; CLAUDE.md's routine runs through Matyan; `matyan-data` is pushed.

**Decisions**
- The incoming gate validates op paths only; other paths (a data repo's README) are kept and never read.
- One change per multi-resolve update; CLI and MCP share the compact renderer and notice rules.
- `tasks/` is frozen history; new work goes into Matyan. No SessionStart hook was added to `.claude/settings.json` (README shows how).

**Next**
- The human reviews the proposed ADRs and the specs (ARCHITECTURE.md "Still open"), and new work starts in Matyan (`matyan prime`, `matyan next`).

## 2026-12-20: M1 checkpoint (fast track)

**Done**
- Specs: format.md (rewritten after the reference implementation found a description-merge bug), runtime.md, mcp.md, cli.md, ui.md; ADRs 0001–0021; docs/plan.md with 62 tasks.
- Reference implementation in Python (`tools/refimpl`) with JSON Schemas and 64 golden vector files; CI runs them on three OSes.
- Rust crates merged: matyan-core (fold, merge3, causality, queries, dump, validation; every vector passes), matyan-store, matyan-index (SQLite, FTS5), matyan-git (plumbing, SHA-1 and SHA-256), matyan-engine and the M1 CLI. 276 tests; `demo/m1.sh` passes.

**Decisions**
- Branch mode never checks out the data branch: plumbing with a private index (runtime.md 9.1).
- The incoming gate validates op paths only; other paths are kept and never read (a data repo created with a README must work).
- Leases end at the earlier of the fold's expiry and local arrival plus the lease (format.md 8.6), so clock skew can't stretch them.
- Description version texts come from each change's causal past (format.md 8.5); the exact multi-parent base is deferred.
- Cancelled dependencies unblock; `next` lists stale active work after ready work.

**Next**
- Merge M2 (MCP), M3 (sync), M4/M5 (links, import) and M6 (TUI) as their agents finish; then dogfood: Matyan tracks itself in this repo.

## 2026-12-20: Gate 0 approved, fast track

**Done**
- Gate 0 approved. T-0001 set to done; Phase 0 committed and pushed.
- Recorded the human's answers in `docs/architecture/clarifications.md` and the standing permissions in `CLAUDE.md`.

**Decisions**
- The human: commit and push freely; Rust; SQLite stays as the index; the UI is Claude's call; compress Phases 1–3 and start implementing with parallel agents.
- Installing the Rust toolchain (rustup) was blocked by the session's permission check, so the Rust build waits for the human to allow it. Meanwhile, all work that doesn't need a compiler goes ahead: the spec, ADRs, a reference fold with test vectors, and prior art.

**Next**
- Write `docs/spec/format.md` (the contract), then run parallel agents for ADRs, the runtime, MCP and CLI specs, the reference fold with test vectors, prior art, and the M1–M6 plan.

## 2026-12-20: Phase 0, bootstrap

**Done**
- Copied the brief verbatim to `docs/BRIEF.md`.
- Created `README.md`, `CLAUDE.md` (working rules, pointer to the brief, current phase, session routine), `docs/adr/README.md` (ADR statuses, index, template), `tasks/README.md` (task format and import mapping), `BOARD.md` and this log.
- Created T-0001 (this bootstrap, in review) and the Phase 1 tasks T-0002 to T-0013.
- At the human's request during the session: recorded new requirements R1 (conflict review and resolution, through the UI or an agent) and R2 (validity gate: never push invalid data, never open it) in `docs/architecture/clarifications.md`, added T-0013 for R1, folded R2 into T-0011, and drew a draft overview diagram in `docs/architecture/ARCHITECTURE.md`.

**Decisions** (open to veto at Gate 0)
- Tasks before implementation use milestones `P0` to `P3`.
- Each Phase 1 topic task writes its own proposed ADRs and its section of ARCHITECTURE.md; T-0012 consolidates them and prepares Gate 1.
- Clarifications go to `docs/architecture/clarifications.md`, and prior art to `docs/architecture/prior-art.md`.
- Task commits carry a `Ticket: T-NNNN` trailer, so M5 can link them.
- The existing MIT `LICENSE` is left untouched until open question 12 is decided (T-0004).
- R1 is read as "merge automatically, then flag conflicts for review", which keeps the brief's conflict-free sync. T-0002 confirms this.
- Language: **Rust**, decided by the human (recorded in `clarifications.md`). T-0004 now records it and chooses the toolchain and crates instead of comparing languages.
- Storage format: our own small op schema on standard encodings (JSON ops, TOML manifest, Markdown views) is the working direction. T-0006 also weighs adopting an existing CRDT format (Automerge) and records why or why not.

**Next**
- Gate 0: waiting for approval. Then commit Phase 0 and start Phase 1 with T-0002 (clarifying questions), and T-0003 (prior art) alongside it.
