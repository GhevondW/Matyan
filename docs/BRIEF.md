# Matyan: project brief

> Matyan (Armenian for "record book", as in Matenadaran) is an open-source, agent-first ticket tracker that stores its data in git.
> This brief is the source of truth for what we are building and how we work. Read it fully before doing anything.
>
> **Edited on 2026-12-20, with the human's approval,** to match the accepted ADRs: no daemon ([ADR-0003](adr/0003-no-daemon-in-v1.md)), the order's tie-break ([ADR-0005](adr/0005-hybrid-logical-clock.md)), the manifest name ([ADR-0010](adr/0010-manifest.md)), branch data written through git plumbing ([ADR-0011](adr/0011-local-state-layout.md)), view checks ([ADR-0012](adr/0012-generated-views.md)), the TUI ([ADR-0013](adr/0013-human-ui-tui.md)) and agents on MCP and the CLI ([ADR-0021](adr/0021-mcp-tool-surface.md)). The original text is in git history (commit 94aa4a6). The open questions of section 5 are answered in [docs/adr/](adr/README.md).

## 1. What we're building

A ticket tracker for **one person running many AI agents** across several projects and machines.

- **Agents** use it through **MCP**, or through the **CLI** when they have a shell (both give the same compact output). **The human** uses the **CLI** and a **TUI** (`matyan ui`).
- **Git** is the only storage and transport. There is no database server and no hosted backend.
- **The thesis:** in the future, one person with agents runs a whole project. Agents are cheap and parallel, so human attention is the scarce resource. Matyan should let agents work through the queue on their own, keep their work across sessions and context compactions, and bring the human only the decisions that need a human.

After it works, I'll use Matyan in my other projects, and Matyan will track its own development.

## 2. How we work: phases and gates

We go phase by phase. **At every gate, stop.** Summarize what you did, list open questions, and wait for my explicit approval. Never start the next phase on your own.

### Phase 0: Bootstrap (no product code)
- Create the repo skeleton: a short `README.md`, `CLAUDE.md`, `docs/`, and `tasks/`.
- `CLAUDE.md` is read every session, so keep it short. It holds the working rules (section 7), a pointer to `docs/BRIEF.md`, and the **current phase**.
- Set up local Markdown task tracking (section 3) and create the tasks for Phase 1.
- **Gate 0.**

### Phase 1: Architecture brainstorm
- Start by asking me clarifying questions. Batch them, and give options plus your recommendation for each.
- Briefly study prior art (Beads, Backlog.md, git-bug and similar git-backed or agent-focused trackers). Summarize what to copy and what to avoid.
- Write `docs/architecture/ARCHITECTURE.md`. Cover components, data flow, the sync procedure, failure modes, trade-offs and the alternatives considered.
- Write an ADR for each significant decision in `docs/adr/NNNN-title.md`, with context, options, decision and consequences. Each ADR stays `proposed` until I approve it.
- Work through the open questions in section 5. End the phase with an explicit list of anything still unresolved.
- **Gate 1.**

### Phase 2: Spec
Write it in `docs/spec/`, precise enough that someone else could write a second, compatible implementation:
- `format.md`: the manifest file, data layout, op schema, IDs, HLC, per-field merge rules, the fold algorithm, generated views, and format versioning and migrations.
- `schemas/*.json`: JSON Schema for the manifest and for every op type.
- `testvectors/`: golden cases, each a set of ops (applied in several shuffled orders) plus the expected final state. Include every conflict case.
- `runtime.md` (planned as `daemon.md`; there is no daemon): process model, the index, the sync procedure step by step, crash safety, and locking between processes.
- `mcp.md`: every tool's name, purpose, parameters, output shape (compact by default), errors and examples.
- `cli.md`: commands, flags and output.
- **Gate 2.**

### Phase 3: Plan
- Break the work into milestones, each demoable end to end, and into tasks in `tasks/`. Every task gets acceptance criteria and dependencies.
- Suggested milestones (adjust if needed):
  - **M1 Core:** op format, fold engine, property tests, SQLite index, CLI, on a single machine
  - **M2 MCP:** stdio MCP server with the agent tools; many agents on one machine through file locks
  - **M3 Sync:** both connection modes (section 4), explicit sync, multiple machines
  - **M4 Agent workflow:** `next` and dependencies, claims with leases, handoff and resume, the `ask_human` inbox, commit-trailer links
  - **M5 Dogfood:** import `tasks/*.md` into Matyan, so Matyan tracks itself
  - **M6 Human UI:** a TUI or small local web board with a sync button and the inbox
- **Gate 3.**

### Phase 4: Implement, one milestone at a time
- For each task: set it to `in_progress`, implement, write tests, update the task file, commit.
- **The end of each milestone is a checkpoint:**
  - all tests pass
  - a short demo script with commands I can run to see it work
  - docs updated (spec changes need my approval first)
  - a summary
- **Stop at each checkpoint and wait for me.**

## 3. Local task tracking (until Matyan can track itself)

Everything lives in `tasks/`:

- **One file per task**, for example `tasks/T-0003-fold-engine.md`:

```markdown
---
id: T-0003
title: Fold engine with per-field merge rules
status: todo            # todo | in_progress | blocked | review | done
milestone: M1
depends_on: [T-0001, T-0002]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
## Acceptance criteria
- [ ] ...
## Notes
## Handoff
Where you stopped, what's next, files touched. Update this before ending a session.
```

- **`tasks/BOARD.md`:** an index table of id, title, status and milestone. Update it whenever a task changes.
- **`tasks/LOG.md`:** the session log, newest entry first. Each entry has the date, what was done, the decisions made and the next step. Write one at the end of every session and at every checkpoint.
- **Marking tasks done:** you may set a task to `done` once all its acceptance criteria are checked and the tests pass. Accepting a milestone is my decision.
- **Keep the format importable:** design it so Matyan can import it in M5 (the frontmatter maps to ticket fields, and the Handoff section maps to a handoff note).

## 4. Product decisions already made

Treat these as requirements. If you see a real problem with one, challenge it in Phase 1 with reasons. Don't change one silently.

### Users and scope
- One person plus many agents. No accounts, auth or permissions in v1.
- Open source.

### Storage: zero merge conflicts by construction
- **The data directory only ever gains new, immutable files.** Every change is one op file with a unique name. Op files are never edited or deleted; a delete is a tombstone op. When both sides of a merge only add different files, git always merges cleanly.
- **State is a deterministic fold over all ops.** Ops are ordered by a Hybrid Logical Clock (HLC), with ties broken by replica ID and then by change ID. Any two machines with the same set of ops must reach identical state, whatever order the ops arrived in. These are CRDT properties, and property-based tests must prove them.
- Per-field merge rules:

| Data | Rule |
|---|---|
| Status, priority, title, assignee | Last writer wins by HLC |
| Labels, dependencies, links | Add/remove set, where add wins |
| Comments, handoff notes, work log | Append only (each a separate op) |
| Claims | Earliest HLC wins; the losing agent is told on its next tool call |
| Description text | 3-way merge; if hunks overlap, the later one wins and the other is kept as a revision comment |
| Delete | Tombstone op |

- Example op (the exact schema is decided in Phase 2):

```json
{"ticket":"lu-7f3k","hlc":"2026-12-20T00:01:12.004Z/3","actor":"laptop/claude-code#s42",
 "op":"set","field":"status","value":"in_progress"}
```

- **IDs** are random short strings with a project prefix (for example `lu-7f3k`), never sequential counters.
- **Markdown views** are generated locally and gitignored, so agents and editors can read and grep plain files. If a view is edited by hand, the next Matyan command compares it with what it generated and turns the difference into ops.
- **The SQLite index** is a disposable cache that can always be rebuilt from the ops. It is never committed.
- **Project settings** (statuses, workflow rules, agent context and conventions) are stored as ops too, so they stay conflict-free.

### Connecting repos
- **Two data locations use the same format:**
  - a. A **separate data repo** that holds many projects.
  - b. **Inside a project's code repo**, on a dedicated orphan branch (for example `matyan-data`) written through git plumbing and never checked out, so the user's worktrees, index and hooks are never touched. Code branches then never fork ticket state, and ticket commits never show up in code history or PRs.
- **The manifest file** sits at the repo root, named `.matyan.toml`. If it exists, the repo is connected to Matyan.
  - **Contents:** keep it tiny: format version, project ID, ID prefix, and data location (`branch:matyan-data` or `repo:<url>#<path>`).
  - **Discovery:** the CLI and the MCP server find it by walking up from the current directory, the way git finds `.git`.
  - **Pointer mode:** in a code repo, the manifest can just point to an external data repo.
- **Trust:** the first time a repo not created on this machine is connected, ask the user to confirm. A manifest or project context could carry instructions to agents.
- **Many projects:** one machine works with many connected repos and projects at once; each command and server finds its project by discovery.

### Sync
- **Explicit sync is the default.** It's available as `matyan sync`, as an MCP tool, and later as a UI button. Auto mode can come later.
- **Between syncs,** ops are written to disk immediately and durably.
- **Sync procedure:**
  1. Commit the pending ops as one commit.
  2. Fetch.
  3. Merge (always clean, because only new files are involved).
  4. Push.
  5. Refold the state.
  If the push is rejected, fetch and retry.
- **Status is always visible:** local ops not yet pushed, remote changes available, and the last fetch time.
- **Optional per-project "sync before claim"** shrinks the window for double claims across machines.
- **Network git operations** shell out to the `git` CLI, so the user's SSH keys and credential helpers just work.

### Runtime
- **No daemon in v1.** Phase 1 found file locks enough: the CLI, the MCP server (stdio) and the TUI each link the same engine, and agents on the same machine coordinate instantly through lock files in the shared data directory. A daemon remains possible later work.
- **Every op records provenance:** actor kind (human or agent), agent name, model, session and machine.

### Agent-facing MCP tools
Keep it to about 10 tools. Outputs are compact by default, with full detail on request:
- `next`, `get`, `search`
- `claim` and `release`, using leases with timeouts
- `create`, with a `discovered_from` link for work found along the way
- `update` and `comment`
- `handoff` and `resume`
- `ask_human`
- `sync`

### Human side
- **Inbox:** an inbox of items that need a human decision (from `ask_human` and from review).
- **Human-only transitions:** an optional setting, for example "only a human can mark done".
- **Code linking:** a `Ticket: lu-7f3k` trailer in code commits links them to the ticket.

## 5. Open questions for Phase 1 (give options and a recommendation for each)
1. **Language:** Go or Rust, built as a single static binary for Linux, macOS and Windows. I'm a C++ engineer; explain the trade-offs (speed to ship, git and SQLite libraries, the MCP SDK, cross-compiling).
2. **Daemon or no daemon.**
3. **Op files:** how granular they are, the directory layout, and how compaction or snapshots work without breaking the add-only rule.
4. **HLC:** implementation details and how clock skew is handled.
5. **Description text:** the exact merge approach.
6. **Claims:** lease semantics across machines when sync is manual.
7. **Views:** the generated view format and how hand edits are detected.
8. **Manifest:** file name and format.
9. **Parallel worktrees:** how agents in separate git worktrees of the same code repo find the same project (originally: the same daemon).
10. **Format evolution:** versioning and migrations, keeping fields a version doesn't recognize.
11. **Human UI scope:** TUI or local web board.
12. **License:** MIT or Apache-2.0.

## 6. Quality bar
- **Convergence:** property-based tests apply random sets of ops in random orders and partitions, and all of them must reach identical state.
- **Golden test vectors** from the spec run in CI.
- **Sync tests** use local bare repos to simulate several machines, with no network.
- **Crash safety:** op writes are atomic (write to a temp file, fsync, rename).
- **Dependencies:** keep the footprint small. CI runs on Linux, macOS and Windows.
- **Agent ergonomics:** MCP responses stay small. Measure the token size of typical responses.

## 7. Working rules (copy these into CLAUDE.md)
- Follow the phases. Never skip a gate; stop and wait for my explicit approval.
- No product code before Phase 3 is approved. Throwaway spikes go in `spikes/`, and only with my approval.
- When a decision matters, ask me with options and your recommendation instead of guessing.
- The docs are the source of truth. If the implementation needs a spec change, propose it before making it.
- Record significant decisions as ADRs.
- Keep the task file, `BOARD.md` and `LOG.md` current. Write a handoff before ending a session or when your context is getting long.
- Make small, focused commits with clear messages, and commit at least at every checkpoint.
- Never push or create remote repos without asking me first.
- Don't add a dependency without explaining why.

## 8. First step
Read this brief, do Phase 0, and stop at Gate 0. After I approve, start Phase 1 by asking your clarifying questions.
