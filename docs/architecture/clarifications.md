# Clarifications

Requirements and answers from the human that refine the brief. Each entry gives the date, what was said, how we read it, and where it is handled. The brief stays the source of truth: if an entry contradicts it, the entry says so, and the brief is edited only after the human approves.

## 2026-12-20: conflict handling and data validity (said during Phase 0)

**What the human said** (paraphrased from short messages):

1. Think through the UI and UX for conflicts. The user must be able to fix them easily, through an agent or through an option in the UI. The user chooses the state of the tickets, or sets the conflict aside and stores things as they are now.
2. Always commit and push a valid state. If the state is invalid or has been changed, report it and do not open the repo's data.
3. When a conflict is between two valid states (ours and the remote's), the user can fix it in the UI: bring ticket statuses, titles and text up to date, remove tickets that are no longer needed, and save the result as the current state. That resolves the conflict.

**How we read it** (to be confirmed in T-0002):

- **R1. Conflict review and resolution.** Git merges stay conflict-free by construction, because op files are only ever added. *Semantic* conflicts still happen. Two machines or agents change the same field concurrently, two agents claim the same ticket, description edits overlap, a ticket is edited on one side and deleted on the other, or concurrent dependency links form a cycle. The brief's merge rules settle each one automatically, and every machine gets the same answer. R1 adds that these conflicts must also be **recorded and shown** (in the inbox). A human in the UI or an agent can then resolve them: keep the merged result, take ours, take theirs, or edit the ticket (status, title, text, or delete it). A resolution is saved as new ops, so the data stays add-only and every machine converges on the same result.
- **R2. Validity gate.** Matyan never commits or pushes ops that fail validation. If fetched data fails validation (a malformed or modified op file, or an unknown format version), Matyan reports it and does not load it. It fails closed instead of working on bad data.

**Consistency with the brief:** both refine the brief rather than contradict it, under one assumption: sync merges automatically and flags conflicts, instead of stopping until a human decides. If sync were to stop, it would conflict with "zero merge conflicts by construction" and with agents working through the queue on their own. T-0002 confirms this.

**Questions this raises for Phase 1:**

- To tell a concurrent overwrite from a deliberate one, each op needs to record what it was based on (for example, which earlier value it replaced). Without that, conflicts can't be detected reliably. (T-0006, T-0013)
- Is resolution per field and per ticket, a whole-project "ours vs remote" review screen, or both? (T-0013)
- Fail closed for the whole project, or set aside only the invalid ops and open the rest read-only? (T-0011)
- May an agent resolve a conflict on its own, or only propose a resolution for the human to accept? (T-0013)

## 2026-12-20: the implementation language is Rust (open question 1)

**Decided by the human:** Matyan is written in Rust.

**Consequences:**
- T-0004 no longer compares Go and Rust. It records this decision as an ADR and chooses the toolchain: the crates, the Rust edition and minimum version, and how the binaries for the three OSes are built.
- SQLite's C source is compiled into the binary (for example by `rusqlite` with its bundled SQLite), so every build target needs a C compiler. Building each OS on its own CI runner covers that; fully static Linux binaries (musl) need extra care.

## 2026-12-20: Gate 0 answers and the fast track

**What the human said:** "commit whenever you want"; "no sql lite is ok"; "we will use rust"; "for UI will use whatever you decide"; "start implementing ... commit and push whenever you want ... run parallel agents ... swarm it".

**How we read it:**
- Gate 0 is approved. Commits *and pushes* are allowed without asking; destructive git operations still need asking.
- SQLite stays as the local, disposable index ("no, SQLite is OK"), and T-0005 does not reopen whether it is needed. **If the human meant "no SQLite", this reading is wrong and the index design changes.**
- The human UI is Claude's call (decided in ADR: TUI).
- Phases 1–3 are compressed into a fast track: Claude makes the design calls, records them as ADRs, writes a short spec, and implementation starts with parallel agents.

## 2026-12-20: approvals after the build

**What the human said:** "Yes cleanup what is not needed approve nex steps continue". This answered a status report that listed, as the human's decisions: the 18 proposed ADRs; editing the brief to match what was built; SQLite as a rebuildable cache; the next work (release binaries, musl and aarch64 Linux builds, benchmarks). The report also asked whether to remove the 11 merged agent worktrees.

**How we read it:**
- The cleanup is approved: the merged agent worktrees and their branches are removed.
- ADR-0002 to ADR-0021 are accepted, and so are the specs (format, runtime, MCP, CLI, UI), the plan (Gate 3) and milestones M2 to M6 (brief, section 3). The license stays MIT (ADR-0002).
- The brief edits are approved and made (ARCHITECTURE.md, former open item 2).
- SQLite stays (already confirmed; ADR-0016).
- The next work goes ahead, including the first release: mt-k4b7m (release binaries and installers), mt-bkqtp (musl and aarch64 Linux in CI), mt-tcc7y (benchmarks), mt-evrxe and mt-ryeer (the lab checks runtime.md section 18 lists).
- **If the human meant less (for example the cleanup and the next work, but not the ADRs), this reading is wrong, and the ADRs go back to `proposed`.**
