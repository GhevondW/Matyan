# Matyan architecture

> **Status: implementation done through M6 (2026-12-20); dogfooding is next ([T-0070](../../tasks/T-0070-matyan-tracks-itself.md)).** This document is a draft of the fast track: Claude made these design calls under the human's fast-track delegation ([clarifications.md](clarifications.md)). Each one is an ADR in [docs/adr/](../adr/README.md). All are `proposed` except Rust, the TUI and SQLite, which are `accepted`. The specs: the data format is [format.md](../spec/format.md), the runtime is [runtime.md](../spec/runtime.md), the agent tools are [mcp.md](../spec/mcp.md), and the commands are [cli.md](../spec/cli.md). The lessons from other trackers are in [prior-art.md](prior-art.md). Where this document and a spec disagree, the spec wins and this document has a bug.

## Overview

```text
 CLIENTS: one process each, all linking the same engine library
 ┌────────────────────┐ ┌────────────────────┐ ┌────────────────────┐ ┌────────────────────┐
 │ agent session 1    │ │ agent session N    │ │ matyan <command>   │ │ matyan ui (TUI)    │
 │ matyan mcp (stdio) │ │ matyan mcp (stdio) │ │ (human or agent)   │ │ (human)            │
 └─────────┬──────────┘ └─────────┬──────────┘ └─────────┬──────────┘ └─────────┬──────────┘
           └──────────────────────┴──────────┬───────────┴──────────────────────┘
                                             │ the same files and index; lock files take turns
 ┌───────────────────────────────────────────▼─────────────────────────────────────────────┐
 │ ENGINE (matyan-engine, inside every process; no daemon, no IPC)                         │
 │                                                                                         │
 │   write   check ─► change file (temp, fsync, rename) ─► ingest ─┬─► SQLite index        │
 │                                                                 ├─► Markdown views      │
 │                                                                 └─► conflicts ─► inbox  │
 │   read    refresh (stat, ingest new files) ─► query the index ─► notices                │
 │   edit    hand-edited view ─► diff against what was generated ─► new change             │
 │   sync    commit ─► fetch ─► gate ─► union merge ─► ingest ─► push        (git CLI)     │
 └───────────────────────────────────────────┬─────────────────────────────────────────────┘
                                             │ change files + git plumbing
 ┌───────────────────────────────────────────▼─────────────────────────────────────────────┐
 │ DATA: add-only, content-addressed change files, the same format in every location       │
 │   branch:  the orphan branch matyan-data of the code repo, never checked out            │
 │   repo:    a separate data repo that holds many projects (bare clone in ~/.matyan)      │
 │   dir:     a plain directory, no sync                                                   │
 │   found through the code repo's .matyan.toml (walk up from cwd, like .git)              │
 └───────────────────────────────────────────┬─────────────────────────────────────────────┘
                                             │ git fetch / git push
                                   ┌─────────▼─────────┐
                                   │    git remote     │ ◄──► other machines, each with its own clients
                                   └───────────────────┘
```

The Phase 0 draft of this diagram had one daemon per machine. There is none: the engine library runs in every process and the processes coordinate through the change files, the SQLite index and lock files ([ADR-0003](../adr/0003-no-daemon-in-v1.md)). Agents use the CLI as well as MCP ([ADR-0021](../adr/0021-mcp-tool-surface.md)); the human UI is a TUI ([ADR-0013](../adr/0013-human-ui-tui.md)); sync validates incoming data before the merge ([ADR-0009](../adr/0009-validity-gate.md)); and branch-mode data is a plain directory under the git dir that Matyan writes itself, with commits and merges built by git plumbing, so the data branch is never checked out ([ADR-0011](../adr/0011-local-state-layout.md)).

Everything the engine keeps (the index, the views, the list of conflicts) is local and can be rebuilt from the change files, which are the only thing git stores.

## Components

One Cargo workspace of eight crates ([ADR-0019](../adr/0019-workspace-layout.md), which planned seven; the TUI moved into its own crate as its follow-up foresaw), built into one binary, `matyan` ([ADR-0001](../adr/0001-rust-and-toolchain.md)).

### matyan-core
Model types, canonical JSON and change IDs, the HLC, change validation, the fold, `merge3` and conflict detection (format.md sections 4–8). Pure: no IO; the clock and randomness are passed in. Holds the property tests and the test-vector runner. Depends on nothing in the workspace.

### matyan-store
Finds and parses the manifest, resolves the data dir, lock dir and state dir, keeps the replica ID, writes change files atomically (temp dotfile, fsync, rename, fsync of the directory on Unix), scans for files, and owns the lock files and the trust store. Depends on core.

### matyan-index
The SQLite index ([ADR-0016](../adr/0016-sqlite-index.md)). Ingests changes and refolds the tickets they touch; answers list, get, search, next, inbox and conflict queries; remembers which files and directories it has read; rebuilds from scratch. Depends on core.

### matyan-git
A thin wrapper over the `git` CLI (git 2.31 or later). It builds commits and union merges with plumbing and a private index, keeps the bare data-repo clone, fetches, computes the gate's diffs, pushes and reads status. It never checks out the data branch, and it runs git with hooks disabled and line-ending conversion off. Every git command runs through it, and it kills git on timeout. Depends on nothing in the workspace.

### matyan-engine
The one API every client uses: open and init, refresh, every write (checking guards and claims, building changes with HLC and `seen`), queries, view generation and hand-edit import, sync with the validity gate, `human_only` checks and claim-loss notices. Synchronous. Depends on core, store, index and git.

### matyan-mcp
The stdio MCP server (`rmcp`) with twelve tools ([ADR-0021](../adr/0021-mcp-tool-surface.md), [mcp.md](../spec/mcp.md)). One long-lived process per agent session. Depends on engine.

### matyan-tui
The terminal UI of [ui.md](../spec/ui.md) (`ratatui`): the board, ticket detail, the inbox, conflict review and the sync key, with a status bar that always shows the sync state ([ADR-0013](../adr/0013-human-ui-tui.md)). It is written against a small backend trait, so its tests run on an in-memory fake. Depends on core and engine.

### matyan-cli
The `matyan` binary: the CLI (`clap`), `matyan ui` (through matyan-tui) and `matyan mcp`. The CLI serves humans and agents alike. Every MCP tool has a CLI twin with the same rules and `--json` output ([cli.md](../spec/cli.md) section 7), and `matyan prime` prints session-start context for agent hooks. The CLI writes as an agent when `MATYAN_AGENT` is set or `CLAUDECODE=1` is in the environment, and as the human otherwise; no flag changes the actor ([cli.md](../spec/cli.md) section 2). Depends on engine, mcp and tui.

## Data flow

### Write path
1. Take `write.lock` in the lock dir.
2. Refresh: ingest any change files the index doesn't have yet.
3. Check the call against the current state: claims, `human_only` statuses, and the guards `if_rev` and `if_status`. On a mismatch, write nothing and return `E_STALE` with the current values.
4. Build the change: the ops, the actor, a new HLC above the greatest one present, and the `seen` vector (format.md sections 5 and 6).
5. Validate it, serialize it canonically, hash it, and name the file ([ADR-0004](../adr/0004-change-files.md)).
6. Write it atomically: temp dotfile, fsync, rename into `ops/<YYYY-MM>/`, fsync the directory.
7. Ingest it into the index and refold the tickets it touches, in one transaction.
8. Release the lock. Regenerate the views of the touched tickets in this worktree.
9. Return the result, with any notices (a lost claim, new conflicts).

### Read path
1. Find the manifest by walking up, or through `MATYAN_MANIFEST`. Resolve the data, lock and state dirs ([ADR-0010](../adr/0010-manifest.md), [ADR-0011](../adr/0011-local-state-layout.md)).
2. Check trust ([ADR-0017](../adr/0017-trust.md)).
3. Import hand edits of views (below).
4. Refresh: stat the month directories, and read and validate only new files. If any file is invalid, the project is blocked ([ADR-0009](../adr/0009-validity-gate.md)).
5. Answer from the index ([runtime.md](../spec/runtime.md) section 1 has the per-operation flow).

### View-edit path
1. Before each command, stat each view in `.matyan/views/`, and hash those whose size or mtime differs from `.generated.json`.
2. Diff each edited view against the values recorded when it was generated.
3. Write one change per edited view through the write path: `set` for scalars, `add`/`remove` for sets, `desc` with `base` set to the recorded head. A scalar that also changed in the state since generation is not written; it is reported ([ADR-0012](../adr/0012-generated-views.md)).
4. Regenerate the view from the new state.

### Sync path
1. Take `sync.lock`. Under `write.lock`, commit the pending change files with plumbing.
2. Without `write.lock`, fetch the data branch by ref name.
3. Under `write.lock`, gate the incoming commit, build the union merge, write the new files into the data dir, ingest and refold.
4. Push. On rejection, go back to step 2, at most 5 times.
5. Report counts and new conflicts, and release `sync.lock`. See [Sync](#sync).

## Agent workflow

- **Start.** A SessionStart hook runs `matyan prime --hook`, or the agent calls `resume` over MCP. Either returns the agent's held tickets with handoff notes, its questions, open conflicts and the project conventions, so work survives sessions and context compaction.
- **Find work.** `next` returns ready tickets: status category todo, every dependency done, not claimed by anyone else; by priority, then age (format.md section 8.9).
- **Claim.** `claim` takes a lease (default 30 minutes), which renews as the agent writes to the ticket. `release` or `handoff` ends it. A lost claim is reported at the top of the agent's next response.
- **Write safely.** `update` with `if_rev` or `if_status` is refused if the ticket changed since the agent read it ([mcp.md](../spec/mcp.md) section 3.9).
- **Discover.** `create` with `discovered_from` links new work to the ticket where it was found.
- **Hand off.** `handoff` writes a handoff note for the next session.
- **Ask.** `ask_human` puts a question in the inbox. The agent sees the answer through `get` or `resume`.
- **Code links.** A `Ticket: <id>` trailer in a code commit links the commit to the ticket: `matyan link scan` reads the code repo's history with git's own trailer parsing and adds `commit:<sha>` links, remembering where each work tree's last scan stopped ([cli.md](../spec/cli.md) section 6.23).

Every step is available as an MCP tool and as a CLI command with `--json` output ([ADR-0021](../adr/0021-mcp-tool-surface.md)). Agents that can run a shell may prefer the CLI, which costs far fewer context tokens ([prior-art.md](prior-art.md), finding F1).

## Process model and coordination on one machine

There is no daemon ([ADR-0003](../adr/0003-no-daemon-in-v1.md)). Each CLI command is a short-lived process, each agent session runs its own long-lived `matyan mcp` process, and the TUI is one more process. All of them link `matyan-engine`.

- **Lock dir and state dir** ([ADR-0011](../adr/0011-local-state-layout.md)). The *lock dir* holds the locks of one data dir. The *state dir* holds one project's index and replica ID. In branch mode both are `<G>/matyan/state/`, where `<G>` is the repo's common git directory, so every worktree of a code repo shares one data dir, one index and one set of locks. In repo mode one lock dir serves every project of the data repo, and each project has its own state dir.
- **One replica per state dir.** All processes that use one state dir form one replica.
- **Three locks**, always taken in this order ([runtime.md](../spec/runtime.md) section 8): `sync.lock` (lock dir) for one whole sync; `views.lock` (per worktree) while ingesting and regenerating views; `write.lock` (lock dir) for each write, each ingest, and the local steps of sync.
- **Writes take turns** on `write.lock` (`std::fs::File::lock`). It covers refresh, the checks, HLC generation, the file write and the index update, so each change is built with full knowledge of every earlier one. It is never held during fetch or push, or while a TUI or MCP server is idle. A `.owner` record names the holder, and a busy lock ends in `E_LOCKED` after a timeout, never in empty results ([prior-art.md](prior-art.md), finding F7).
- **Reads don't lock.** SQLite in WAL mode lets readers run during a write.
- **Instant coordination.** A claim is in the index before its writer releases the lock, so the next agent's `claim` sees it and is refused. Two agents on one machine never produce a claim conflict. A write based on a stale read is caught by the guards, not by conflict detection, because writes on one replica are always informed.
- **Refresh.** Before each tool call or command, a process stats the month directories and lists only those that changed. A refresh with nothing new costs a few `stat` calls (runtime.md section 6).
- **Crash safety.** A crash before the rename leaves only a temp dotfile, which readers ignore and the next writer deletes. A crash after the rename leaves a file that the next refresh ingests. The OS releases the locks of a dead process.
- **Clock and identity.** The HLC needs no clock file, because the index knows the greatest HLC present ([ADR-0005](../adr/0005-hybrid-logical-clock.md)). `replica.json` binds the replica ID to the path of the state dir, and sync detects an ID duplicated by a copy ([ADR-0006](../adr/0006-causality-with-seen-vectors.md)).

## Sync

Sync is explicit: `matyan sync`, the `sync` tool, or the TUI's sync key ([ADR-0020](../adr/0020-sync-procedure.md)). The steps S0–S6, the git commands and crash recovery are in [runtime.md](../spec/runtime.md) sections 9 and 10. In short:

- Network operations shell out to `git`, so the user's keys and credential helpers work. Without a terminal, git runs non-interactively and fails instead of prompting. Network commands time out after 120 s.
- Matyan never runs `git merge` and never checks out the data branch. Commits and merges are built with a private index and moved with compare-and-set `update-ref`. A merge is a union commit with two parents.
- The fetch is by ref name into `refs/remotes/<r>/<b>`. The gate diffs the incoming commit against every merge base from `git merge-base --all`, or against the empty tree for unrelated histories. Nothing reaches the data dir before the gate passes.
- `sync.lock` keeps syncs from interleaving. `write.lock` is held only for the local steps, so agents keep writing during fetch and push.
- The refold runs right after the merge, so local readers see remote changes even if the push then fails.
- The push is `git push --porcelain --no-verify --no-signed <r> <sha>:refs/heads/<b>`. A rejection is retried after a new fetch, at most 5 times. "Pushed" is reported only from git's result for that ref.
- Status needs no network: pending, unpushed and incoming changes, ahead/behind against the tracking ref, and the last fetch time (runtime.md section 11).
- Branch mode syncs one data branch per repository with the branch's remote, else `origin`, else the only remote. Repo mode syncs the bare clone of the data repo with `origin`. Dir mode has no sync.

## Conflicts and the inbox (R1)

Git merges never conflict, because both sides only add files. Semantic conflicts still happen when two replicas write concurrently, that is, when neither had seen the other's change ([ADR-0006](../adr/0006-causality-with-seen-vectors.md)). The merge rules pick a result at once, the same on every replica ([ADR-0007](../adr/0007-merge-rules.md)). The fold also records the conflict, so a human or an agent can review it ([ADR-0008](../adr/0008-semantic-conflicts-and-inbox.md)).

| Kind | When | Automatic result |
|---|---|---|
| `field` | Concurrent `set`s of one field with different values | The later value |
| `desc` | Concurrent description edits with overlapping hunks | The later text in the overlapping hunks; the losing text kept as a `revision` note |
| `claim` | Concurrent claims of one ticket | The earliest claim; the loser is told on its next tool call |
| `delete` | A delete concurrent with other edits of the ticket | Deleted; the edits are kept on the deleted ticket |
| `create` | Two replicas create the same ID | One ticket with both histories |
| `cycle` | Concurrent `deps` that form a cycle (derived at query time) | The cycle stays until a dependency is removed |

- **Sync never stops for a conflict.** State is always defined. Unresolved conflicts are listed in the inbox, next to unanswered `ask_human` questions and tickets in review. Claim conflicts go to the losing agent instead. Beads shows why: its sync halts on conflicts and resolves whole rows ([prior-art.md](prior-art.md), "Avoid" item 3).
- **Review.** One entry per conflict, grouped by ticket, with a filter for "brought in by the last sync". The TUI shows the candidates side by side, each with value, actor, machine and time ([ADR-0013](../adr/0013-human-ui-tui.md)). The CLI and the `update` tool offer the same actions (mcp.md section 3.7).
- **Actions.** Keep the merged result, take ours, take theirs, edit (status, title, text, labels, dependencies), delete the ticket, dismiss (set it aside and keep the state as it is), keep all, or, for an ID collision, split the ticket in two. Each action is one new change: the ops for the chosen state plus a `resolve` op. The fix syncs and converges like any other write. A later informed write also resolves a conflict.
- **Same machine.** Agents on one machine are one replica, so their writes never conflict. Claims and the `if_rev`/`if_status` guards keep them from overwriting each other.

## Validity gate (R2)

Matyan only commits and pushes valid data, and never opens invalid data ([ADR-0009](../adr/0009-validity-gate.md), format.md section 10). Validation looks only at the bytes and the path of each file, never at a clock, so every replica agrees on it.

1. **Before writing** a change, the engine validates it.
2. **Before committing**, sync validates every pending file and commits exactly those.
3. **Before merging**, the gate diffs the incoming commit against every merge base and reads every added blob from git. On op paths (any path with an `ops` segment), only additions of valid change files are allowed; anything else rejects the whole merge, every bad path is reported, and local data stays as it was. Other paths (a README the data repo was created with, a project's `.gitattributes`) are not validated: they are kept in the merge and never read. An incoming change with a newer, unsupported `v` stops the sync with "upgrade Matyan", and the local project stays open ([ADR-0014](../adr/0014-format-versioning.md)).
4. **At open and on every refresh**, any invalid file under `ops/`, or any local change with an unsupported `v`, blocks the project for reading and for writing.

`matyan doctor` lists each bad file with the reason, and `doctor --fix` restores it from git or from the index. The policy is fail closed for the whole project: a state folded from part of the data could differ from every other replica's, and agents would act on it.

## Failure modes

| Failure | Effect | Recovery |
|---|---|---|
| Crash before a change file's rename | A temp dotfile; no change | None needed; readers ignore it and the next writer deletes it |
| Crash after a rename or a merge, before the index update | The index lacks those changes | The next refresh ingests them |
| Crash inside a sync step | Loose git objects, a stale private-index lock, or data files behind the branch tip | The next sync or open finishes the job; the user's index and worktrees are never involved |
| Index corrupt, or its schema changed | Queries fail or return stale data | Drop the index and rebuild it from the change files |
| Disk full | The write fails before the rename | Error to the caller; nothing partial on disk; the index transaction rolls back |
| Lock busy for too long | Writers wait | `E_LOCKED` naming the holder (pid, command, start time); never empty results |
| Network down, or authentication fails | Fetch or push fails | Local work continues; status shows the last fetch time; sync again later |
| Git or `ssh` hangs, or wants a password with no terminal | Sync would wait forever | Git runs non-interactively and is killed on timeout; no lock is held meanwhile; sync reports the failure |
| Push rejected again and again | Local commits stay unpushed | Up to 5 fetch, merge and push rounds, then a report; the next sync continues |
| Remote rewritten or force-pushed | A warning | The union merge restores the dropped files; a rewrite that commits deletions is refused by the gate |
| Invalid or modified local change file | The project is blocked | `matyan doctor --fix` restores it from git or from the index |
| Incoming invalid file, or a newer `v` | No merge; the local project stays open | Fix the remote with a normal commit, or upgrade Matyan |
| Data branch checked out or changed by hand | Sync refuses, or the project is blocked | Switch that worktree away; restore the branch tip; `matyan doctor` |
| A clock far ahead on one machine | A `clock_skew` warning; its writes win races; leases stay bounded by local arrival time (format.md section 8.6) | Fix the clock; write the affected values again |
| Concurrent edits on two machines | A semantic conflict in the inbox | Resolve it, or keep the automatic result |

## Trade-offs

- **Add-only files or a smaller repo.** Merges never conflict and every change can be audited, but history only grows ([ADR-0004](../adr/0004-change-files.md), [ADR-0018](../adr/0018-no-compaction-in-v1.md)).
- **Fail closed or stay available.** One bad file blocks a project on that machine, in exchange for never working on a wrong state ([ADR-0009](../adr/0009-validity-gate.md)). Newer-version data blocks only sync, not the local project ([ADR-0014](../adr/0014-format-versioning.md)).
- **No daemon or pushed updates.** No IPC, lifecycle or version skew, but each process checks for changes itself, nothing watches views, and there is no auto-sync yet ([ADR-0003](../adr/0003-no-daemon-in-v1.md)).
- **Plumbing or a checked-out worktree.** About 150 lines of git plumbing buy immunity to copies, hooks, line-ending conversion and branch lock-in; users browse the data with `git log` and `git show` instead of `cd` ([ADR-0011](../adr/0011-local-state-layout.md)).
- **Merge and flag, or stop and ask.** Agents never stall, but an automatic result is live until someone reviews it ([ADR-0008](../adr/0008-semantic-conflicts-and-inbox.md)).
- **Clock-independent validity or protection from bad clocks.** Every replica agrees on the data, but a wrong clock is only reported ([ADR-0005](../adr/0005-hybrid-logical-clock.md)).
- **Causality per replica or per agent.** `seen` stays small, but writes on one machine never raise conflicts, so guards must catch stale writes there ([ADR-0006](../adr/0006-causality-with-seen-vectors.md), [ADR-0021](../adr/0021-mcp-tool-surface.md)).
- **Content-addressed files or hand-editable data.** Any change to a change file is detected, so the generated views are the only editable surface ([ADR-0012](../adr/0012-generated-views.md)).
- **Two agent surfaces or one.** MCP and the CLI both serve agents, at the cost of keeping them in step ([ADR-0021](../adr/0021-mcp-tool-surface.md)).
- **TUI or web board.** One binary that works over SSH, with a plainer UI ([ADR-0013](../adr/0013-human-ui-tui.md)).
- **The `git` CLI or a git library.** The user's authentication just works, at the cost of one process per git command ([ADR-0020](../adr/0020-sync-procedure.md)).

## Alternatives considered

The evidence from Beads, Backlog.md, git-bug and others behind several of these choices is in [prior-art.md](prior-art.md).

| Decision | Chosen | Main alternatives rejected | ADR |
|---|---|---|---|
| Language | Rust | Go | [ADR-0001](../adr/0001-rust-and-toolchain.md) |
| License | MIT | Apache-2.0; MIT OR Apache-2.0 | [ADR-0002](../adr/0002-mit-license.md) |
| Process model | No daemon; lock files | A daemon per machine; an optional daemon | [ADR-0003](../adr/0003-no-daemon-in-v1.md) |
| Storage unit | One content-addressed change per file | One op per file; JSONL files; git objects; Automerge | [ADR-0004](../adr/0004-change-files.md) |
| Clock skew | Accept and warn | Reject or clamp future times | [ADR-0005](../adr/0005-hybrid-logical-clock.md) |
| Causality | Bounded `seen` per replica | `prev` pointers; per-actor version vectors; git ancestry; a full `seen` | [ADR-0006](../adr/0006-causality-with-seen-vectors.md) |
| Description merge | Line-based `merge3` | A text CRDT; last writer wins | [ADR-0007](../adr/0007-merge-rules.md) |
| Conflicts | Derived by the fold; merge and flag | Sync stops; conflict records written by clients | [ADR-0008](../adr/0008-semantic-conflicts-and-inbox.md) |
| Invalid data | Fail closed; strict gate | Quarantine, read-only or read-write | [ADR-0009](../adr/0009-validity-gate.md) |
| Manifest | `.matyan.toml` | `matyan.toml`; JSON; YAML | [ADR-0010](../adr/0010-manifest.md) |
| Local state and branch data | Common git dir; plumbing, no checkout | Per-worktree state; a registered worktree; `--relative-paths` worktrees | [ADR-0011](../adr/0011-local-state-layout.md) |
| Views | Markdown, stat and hash check before each command | JSON; a file watcher; a check at sync | [ADR-0012](../adr/0012-generated-views.md) |
| Human UI | TUI | Web board; both | [ADR-0013](../adr/0013-human-ui-tui.md) |
| Versioning | Per-change `v`; gate at the merge | Project version with rewrites; unknown ops as no-ops; best effort | [ADR-0014](../adr/0014-format-versioning.md) |
| Ticket IDs | Prefix plus 5 random characters | Counters; hash-derived IDs; longer IDs | [ADR-0015](../adr/0015-ticket-ids.md) |
| Index | SQLite | An in-memory fold; a pure-Rust store | [ADR-0016](../adr/0016-sqlite-index.md) |
| Trust | First use, per data location | None; per version of the context | [ADR-0017](../adr/0017-trust.md) |
| Compaction | None in v1 | Snapshots; history rewrite; partial clones | [ADR-0018](../adr/0018-no-compaction-in-v1.md) |
| Code layout | A workspace of focused crates around a pure core (eight crates) | One crate; many tiny crates | [ADR-0019](../adr/0019-workspace-layout.md) |
| Sync | `git` CLI, plumbing union merge, short locks | A git library; `git merge`; rebase; a lock for the whole sync | [ADR-0020](../adr/0020-sync-procedure.md) |
| Agent tools | Twelve tools over MCP and the CLI, with guards | MCP only; CLI only; more MCP tools | [ADR-0021](../adr/0021-mcp-tool-surface.md) |

## Unresolved

Still open:

1. **Approvals.** The proposed ADRs (all except 0001, 0013 and 0016, which are accepted) and the fast-track specs, which are drafts, wait for the human, who may veto any of them. Milestones M2 to M6 have their checkpoint tasks done, but accepting a milestone is the human's decision (brief, section 3). Owner: the human.
2. **Brief edits.** The brief still describes a daemon (section 4, Runtime, and the view hand edits of section 4, Storage), ties broken by actor ID (section 4, Storage; format.md section 6 breaks them by replica ID, then change ID), MCP as the agents' only interface (section 1), a hidden worktree for the data branch (section 4, Connecting repos) and a `daemon.md` spec (Phase 2). Editing it needs the human's approval. Owner: the human, with [ADR-0003](../adr/0003-no-daemon-in-v1.md), [ADR-0005](../adr/0005-hybrid-logical-clock.md), [ADR-0011](../adr/0011-local-state-layout.md) and [ADR-0021](../adr/0021-mcp-tool-surface.md).
3. **License.** MIT stays unless the human prefers "MIT OR Apache-2.0". Owner: [ADR-0002](../adr/0002-mit-license.md).
4. **Release builds.** The release profile of [ADR-0001](../adr/0001-rust-and-toolchain.md) (`lto = "thin"`, `codegen-units = 1`, `strip = true`) is not in `Cargo.toml` yet, and there are no release builds or installers: the static musl and aarch64 Linux targets are untested. A default release build of `matyan` is 13.2 MB on macOS arm64. Owner: ADR-0001; [plan.md](../plan.md), "Not planned yet".
5. **Not verified yet.** The cost estimates of [runtime.md](../spec/runtime.md) section 6 (no benchmarks replace them yet), and the items runtime.md section 18 lists as not verified in the lab: ssh `BatchMode`, and GitHub's refusal of fetches by SHA-256 object ID. Owner: runtime.md.
6. **A spec disagreement.** format.md section 3 says the version 1 gate refuses an incoming merge that adds reserved names such as `snapshots/`, but format.md section 10, runtime.md section 9.4 and the code validate op paths only and keep other paths. Owner: format.md.
7. **Integration gaps** between the CLI, MCP and the TUI: per-conflict resolutions in one write, the TUI's sync key and status bar on the engine's sync and status, and compact notices that match MCP's. Owner: [T-0076](../../tasks/T-0076-integration-polish.md).
8. **Dogfooding.** Matyan tracking its own tasks on `matyan-data` in this repository, and the problems the first sessions find. Owner: [T-0070](../../tasks/T-0070-matyan-tracks-itself.md), [T-0071](../../tasks/T-0071-m5-checkpoint.md).

Later work that is not planned yet (auto-sync, a daemon, a web board, snapshots, schema checks of change files in CI) is listed in [plan.md](../plan.md).

Resolved since the first draft:

- **How branch-mode data reaches the disk:** plumbing with a private index, never a checkout ([ADR-0011](../adr/0011-local-state-layout.md); runtime.md section 9.1).
- **Gate scope outside `ops/`:** on op paths only additions of valid change files; other paths are kept in the merge and never read (format.md section 10; runtime.md section 9.4; [ADR-0009](../adr/0009-validity-gate.md)).
- **A lock around git:** `sync.lock` for whole syncs, with a bounded wait; `write.lock` only for local steps (runtime.md sections 8 and 10).
- **Checks that grow with history:** stat-based refresh, a stat sweep at sync, and hashing only changed views (runtime.md sections 6, 10 and 15).
- **Stale views:** generated values recorded, and a stale scalar edit is not written (format.md section 12).
- **Gaps in format.md:** delete-candidate order, the cycle conflict ID, temp dotfiles, the file-name counter, HLC counter overflow, and `#` in `repo:` URLs (format.md sections 2, 3, 4.3, 5, 8.7 and 8.9).
- **Guards:** `if_rev` and `if_status` (mcp.md section 3.9; cli.md).
- **Splitting an ID collision:** a conflict choice (mcp.md section 3.7).
- **Replica IDs duplicated by a copy:** detected at merge (runtime.md section 4).
- **Remote choice and git timeouts:** runtime.md section 9.2.
- **What "no sql lite is ok" meant:** SQLite stays as the index; the human confirmed it and accepted [ADR-0016](../adr/0016-sqlite-index.md) ([clarifications.md](clarifications.md)). The bundled SQLite has FTS5, which full-text search uses (runtime.md section 7).
- **Clock skew and leases** (finding F3): a lease ends at the earlier of the fold's `expires_ms` and the local time this replica first stored the holder's last claim change plus the lease; a change more than 10 minutes ahead raises a `clock_skew` warning; the deterministic fold does not change (format.md section 8.6).
- **The first draft's spec disagreements:** the gate scope (above); `seen` is the bounded vector [ADR-0006](../adr/0006-causality-with-seen-vectors.md) relies on (runtime.md section 5, step 6); the CLI detects agents and a random session has 8 characters (runtime.md section 1; cli.md section 2; mcp.md section 2).
- **Agent permissions on conflicts:** agents may resolve conflicts in v1 ([ADR-0008](../adr/0008-semantic-conflicts-and-inbox.md); mcp.md section 3.7). A project setting that restricts them is later work.
- **Commit-trailer links:** an explicit `matyan link scan`, not a git hook or a sync step; it reads trailers with git's own parser and remembers where each work tree's scan stopped (cli.md section 6.23; [T-0067](../../tasks/T-0067-commit-trailer-links.md)).
