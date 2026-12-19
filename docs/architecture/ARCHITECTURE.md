# Matyan architecture

> **Status: draft.** Only the overview below exists so far. It was drawn during Phase 0, at the human's request, from the brief and the requirements in [clarifications.md](clarifications.md). Phase 1 (tasks T-0002 to T-0013) writes the rest of this document and may change the picture, for example if the daemon turns out to be unnecessary (open question 2).

## Overview (draft)

```text
 CLIENTS: thin, keep no state of their own
 ┌────────────────────┐ ┌────────────────────┐ ┌──────────────┐ ┌─────────────────────┐
 │ agent session 1    │ │ agent session N    │ │ matyan CLI   │ │ TUI / web board     │
 │ matyan mcp (stdio) │ │ matyan mcp (stdio) │ │ (human)      │ │ (human, M6)         │
 └─────────┬──────────┘ └─────────┬──────────┘ └──────┬───────┘ └──────────┬──────────┘
           └──────────────────────┴─────────┬─────────┴────────────────────┘
                                            │ local IPC
 ┌──────────────────────────────────────────▼─────────────────────────────────────────┐
 │ DAEMON: one per machine, serves every connected project                            │
 │                                                                                    │
 │   write   validate ─► append op ─► fold ─┬─► SQLite index (cache)                  │
 │                                          ├─► Markdown views (gitignored)           │
 │                                          └─► conflicts ─► inbox (human or agent)   │
 │   edit    hand-edited view ─► diff against what was generated ─► new ops           │
 │   sync    commit ─► fetch ─► merge ─► validate ─► push ─► refold      (git CLI)    │
 └──────────────────────────────────────────┬─────────────────────────────────────────┘
                                            │ op files + git commands
 ┌──────────────────────────────────────────▼─────────────────────────────────────────┐
 │ DATA: add-only, immutable op files, same format in both locations                  │
 │   a) a separate data repo that holds many projects, or                             │
 │   b) the orphan branch matyan-data, in a hidden worktree of the code repo          │
 │   found through the code repo's .matyan.toml (walk up from cwd, like .git)         │
 └──────────────────────────────────────────┬─────────────────────────────────────────┘
                                            │ fetch / push
                                  ┌─────────▼─────────┐
                                  │    git remote     │ ◄──► other machines, each with its own daemon
                                  └───────────────────┘
```

How to read it:

- **Write path.** Every client call that changes something becomes one op file. It is validated, then written atomically (temp file, fsync, rename). The daemon folds it into the state, updates the SQLite index and the Markdown views, and records any semantic conflict for the inbox.
- **Edit path.** When someone edits a generated view by hand, the daemon compares it with what it generated and turns the difference into new ops.
- **Sync path.** `matyan sync` commits the pending ops, fetches, merges, validates the result, pushes and refolds. A git merge never conflicts, because op files are only ever added. Data that fails validation is never pushed and never opened (requirement R2).
- **Conflicts** are semantic, never git merge conflicts: two valid changes to the same thing, for example two machines setting different statuses. The merge rules settle each one automatically. The conflict is also recorded, and a human or an agent can review it and keep, pick or edit the result (requirement R1).
- **Everything shown inside the daemon is local and rebuildable** from the op files, which are the only thing git stores.
