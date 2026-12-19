# Matyan architecture

> **Status: draft (fast track, 2026-12-20).** Claude made these design calls under the human's fast-track delegation ([clarifications.md](clarifications.md)). Each one is an ADR in [docs/adr/](../adr/README.md). All are `proposed` except Rust, the TUI and SQLite, which are `accepted`. The data format is [format.md](../spec/format.md), the runtime is [runtime.md](../spec/runtime.md), the agent tools are [mcp.md](../spec/mcp.md), and the lessons from other trackers are [prior-art.md](prior-art.md). Where this document and a spec disagree, the spec wins and this document has a bug.

## Overview

```text
 CLIENTS: every process links the same engine library (no daemon)
 ┌────────────────────┐ ┌────────────────────┐ ┌──────────────┐ ┌─────────────────────┐
 │ agent session 1    │ │ agent session N    │ │ matyan CLI   │ │ matyan ui (TUI)     │
 │ matyan mcp (stdio) │ │ matyan mcp (stdio) │ │ (human)      │ │ (human, M6)         │
 │ + engine           │ │ + engine           │ │ + engine     │ │ + engine            │
 └─────────┬──────────┘ └─────────┬──────────┘ └──────┬───────┘ └──────────┬──────────┘
           └──────────────────────┴─────────┬─────────┴────────────────────┘
                                            │ write lock + shared local state
 ┌──────────────────────────────────────────▼─────────────────────────────────────────┐
 │ ENGINE (runs inside each process; writers take the project write lock)             │
 │                                                                                    │
 │   write   validate ─► append change ─► fold ─┬─► SQLite index (WAL)                │
 │                                              ├─► Markdown views (per worktree)     │
 │                                              └─► conflicts ─► inbox                │
 │   edit    hand-edited view ─► diff against what was generated ─► new change        │
 │   sync    commit ─► fetch ─► validate incoming ─► merge ─► push ─► refold          │
 │                                                                                    │
 │   local state: index.sqlite, write.lock, replica.json in .git/matyan/state/,       │
 │   shared by every worktree of the code repo                                        │
 └──────────────────────────────────────────┬─────────────────────────────────────────┘
                                            │ change files + git CLI
 ┌──────────────────────────────────────────▼─────────────────────────────────────────┐
 │ DATA: add-only change files ops/YYYY-MM/<time>-<n>-<hash>.json (same format)       │
 │   a) a separate data repo that holds many projects,                                │
 │   b) the orphan branch matyan-data, in a hidden worktree of the code repo, or      │
 │   c) a plain local directory (dir:, no sync)                                       │
 │   found through the code repo's .matyan.toml (walk up from cwd, like .git)         │
 └──────────────────────────────────────────┬─────────────────────────────────────────┘
                                            │ fetch / push
                                  ┌─────────▼─────────┐
                                  │    git remote     │ ◄──► other machines, each its own replica
                                  └───────────────────┘
```

The diagram shows v1 as decided. There is no daemon: the `matyan-engine` library runs inside every client process ([ADR-0003](../adr/0003-no-daemon-in-v1.md)). The processes of one replica share the change files and the SQLite index and take turns through a file lock. Agents use the CLI as well as MCP ([ADR-0021](../adr/0021-mcp-tool-surface.md)). The human UI is a TUI ([ADR-0013](../adr/0013-human-ui-tui.md)). Sync validates incoming data before the merge ([ADR-0009](../adr/0009-validity-gate.md)). Branch-mode data lives in a hidden directory under `.git`, which may not be a registered worktree ([ADR-0011](../adr/0011-local-state-layout.md)).

Everything in the engine box is local and can be rebuilt from the change files, which are the only thing git stores.

## Components

One Cargo workspace of seven crates ([ADR-0019](../adr/0019-workspace-layout.md)), built into one binary, `matyan` ([ADR-0001](../adr/0001-rust-and-toolchain.md)).

### matyan-core
Model types, canonical JSON and change IDs, the HLC, change validation, the fold, `merge3` and conflict detection (format.md sections 4–8). Pure: no IO; the clock and randomness are passed in. Holds the property tests and the test-vector runner. Depends on nothing in the workspace.

### matyan-store
Finds and parses the manifest, resolves the data location and the state directory, keeps the replica ID, writes change files atomically (temp dotfile, fsync, rename, fsync of the directory on Unix), scans for files, and owns the write lock and the trust store. Depends on core.

### matyan-index
The SQLite index ([ADR-0016](../adr/0016-sqlite-index.md)). Ingests changes and refolds the tickets they touch; answers list, get, search, next, inbox and conflict queries; remembers which files it has read; rebuilds from scratch. Depends on core.

### matyan-git
A thin wrapper over the `git` CLI: the orphan branch and the hidden data directory, data-repo clones, commit, fetch, inspection of incoming changes, merge, push with retry, ahead/behind. The only crate that starts processes, and it kills them on timeout. Depends on nothing in the workspace.

### matyan-engine
The one API every client uses: open and init, refresh, every write (building changes with HLC and `seen`, checking guards and claims), queries, view generation and hand-edit import, sync with the validity gate, `human_only` checks and claim-loss notices. Synchronous. Depends on core, store, index and git.

### matyan-mcp
The stdio MCP server (`rmcp`) with twelve tools ([ADR-0021](../adr/0021-mcp-tool-surface.md), [mcp.md](../spec/mcp.md)). One long-lived process per agent session. Depends on engine.

### matyan-cli
The `matyan` binary: the CLI (`clap`), `matyan ui` (the TUI, `ratatui`) and `matyan mcp`. The CLI serves humans and agents alike: every MCP tool has a CLI twin with the same name and `--json` output, and `matyan prime` prints session-start context for agent hooks. Depends on engine and mcp.

## Data flow

### Write path
1. Take the project write lock, `<state>/write.lock`.
2. Refresh: ingest any change files the index doesn't have yet.
3. Check the call against the current state: claims, `human_only` statuses, and the guards `if_rev` and `if_status`. On a mismatch, write nothing and return the current value.
4. Build the change: the ops, the actor, a new HLC above the greatest one present, and the bounded `seen` vector (format.md sections 5 and 6).
5. Validate it, serialize it canonically, hash it, and name the file ([ADR-0004](../adr/0004-change-files.md)).
6. Write it atomically: temp dotfile, fsync, rename into `ops/<YYYY-MM>/`, fsync the directory.
7. Ingest it into the index and refold the tickets it touches, in one transaction.
8. Release the lock. Regenerate the views of the touched tickets in this worktree.
9. Return the result, with any notices (a lost claim, new conflicts).

### Read path
1. Find the manifest by walking up, or through `MATYAN_MANIFEST`. Resolve the data location and the state directory ([ADR-0010](../adr/0010-manifest.md), [ADR-0011](../adr/0011-local-state-layout.md)).
2. Check trust ([ADR-0017](../adr/0017-trust.md)).
3. Check validity. If any file under `ops/` is invalid, stop and report ([ADR-0009](../adr/0009-validity-gate.md)).
4. Refresh the index if new files appeared. Writers ingest their own changes, so this only catches files added another way.
5. Import hand edits of views (below), then answer from the index.

### View-edit path
1. Before each command, hash each view in `.matyan/views/` and compare it with `.generated.json`.
2. Parse each changed view and diff it against what was generated.
3. Write one change per edited view through the write path: `set` for scalars, `add`/`remove` for sets, `desc` with `base` set to the recorded head ([ADR-0012](../adr/0012-generated-views.md)).
4. Regenerate the view from the new state.

### Sync path
1. Under the lock, commit the pending change files.
2. Without the lock, fetch.
3. Under the lock, gate the incoming diff, merge, ingest and refold.
4. Push. On rejection, go back to step 2, at most 5 times.
5. Check the remote ref, then report counts and new conflicts. See [Sync](#sync).

## Agent workflow

- **Start.** A SessionStart hook runs `matyan prime`, or the agent calls `resume` over MCP. Either returns the agent's held tickets with handoff notes, its questions, open conflicts and the project conventions, so work survives sessions and context compaction.
- **Find work.** `next` returns ready tickets: status category todo, every dependency done, not claimed by anyone else; by priority, then age (format.md section 8.9).
- **Claim.** `claim` takes a lease (default 30 minutes), which renews as the agent writes to the ticket. `release` or `handoff` ends it. A lost claim is reported at the top of the agent's next response.
- **Write safely.** `update` with `if_rev` or `if_status` is refused if the ticket changed since the agent read it.
- **Discover.** `create` with `discovered_from` links new work to the ticket where it was found.
- **Hand off.** `handoff` writes a handoff note for the next session.
- **Ask.** `ask_human` puts a question in the inbox. The agent sees the answer through `get` or `resume`.
- **Code links.** A `Ticket: <id>` trailer in a code commit links the commit to the ticket. How the link is recorded is still open (Unresolved, item 14).

Every step is available as an MCP tool and as a CLI command with `--json` output ([ADR-0021](../adr/0021-mcp-tool-surface.md)). Agents that can run a shell may prefer the CLI, which costs far fewer context tokens ([prior-art.md](prior-art.md), finding F1).

## Process model and coordination on one machine

There is no daemon ([ADR-0003](../adr/0003-no-daemon-in-v1.md)). Each CLI command is a short-lived process, each agent session runs its own long-lived `matyan mcp` process, and the TUI is one more process. All of them link `matyan-engine`.

- **One replica per state directory.** All processes that use one state directory form one replica. In branch mode the state directory sits under `git rev-parse --git-common-dir`, so every worktree of a code repo shares one data directory, one index and one lock ([ADR-0011](../adr/0011-local-state-layout.md)).
- **Writes take turns** on the exclusive write lock (`std::fs::File::lock`). The lock covers refresh, the checks, HLC generation, the file write and the index update, so each change is built with full knowledge of every earlier one.
- **The lock is short.** It is never held during fetch or push, or while a TUI or MCP server is idle. The lock file names its holder, and a busy lock ends in a timeout error, never in empty results ([prior-art.md](prior-art.md), finding F7).
- **Reads don't lock.** SQLite in WAL mode lets readers run during a write.
- **Instant coordination.** A claim is in the index before its writer releases the lock, so the next agent's `claim` sees it and is refused. Two agents on one machine never produce a claim conflict. A write based on a stale read is caught by the guards, not by conflict detection, because writes on one replica are always informed.
- **Refresh.** Each MCP server checks for new change files before each tool call, at a cost proportional to the new files. Only files added outside Matyan's write path, such as by a hand `git pull`, are found this way.
- **Crash safety.** A crash before the rename leaves only a temp dotfile, which readers ignore. A crash after the rename leaves a file that the next refresh ingests. The OS releases the lock of a dead process.
- **Clock and identity.** The HLC needs no clock file, because the index knows the greatest HLC present ([ADR-0005](../adr/0005-hybrid-logical-clock.md)). `replica.json` binds the replica ID to the path of the state directory ([ADR-0006](../adr/0006-causality-with-seen-vectors.md)).

## Sync

Sync is explicit: `matyan sync`, the `sync` tool, or the TUI's sync key ([ADR-0020](../adr/0020-sync-procedure.md)). The procedure step by step, the git commands and crash recovery are in [runtime.md](../spec/runtime.md). In short:

- Network operations shell out to `git`, so the user's keys and credential helpers work. Without a terminal, git runs non-interactively and fails instead of prompting.
- The write lock is held only for the local steps (the commit; the gate, merge and ingest), so agents keep writing during fetch and push.
- The gate runs before the merge, so a bad remote never reaches local data.
- The refold runs right after the merge, so local readers see remote changes even if the push then fails.
- A rejected push is retried after a new fetch, at most 5 times. "Pushed" is reported only after the remote ref is checked.
- Status needs no network: pending changes (uncommitted files), ahead/behind (`git rev-list --left-right --count` against the remote branch as of the last fetch), and the last fetch time.
- Branch mode syncs the orphan branch with the code repo's remote, repo mode syncs the data-repo clone, and dir mode has no sync.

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
3. **Before merging**, sync checks the incoming diff. Only additions of valid change files are allowed. Anything else stops the merge, every bad path is reported, and local data stays as it was. An incoming change with a newer, unsupported `v` stops the sync with "upgrade Matyan to sync", and the local project stays open ([ADR-0014](../adr/0014-format-versioning.md)).
4. **At open**, any invalid file under `ops/`, or any local change with an unsupported `v`, keeps the project closed for reading and for writing.

`matyan doctor` lists each bad file with the reason and how to recover. The policy is fail closed for the whole project: a state folded from part of the data could differ from every other replica's, and agents would act on it.

## Failure modes

| Failure | Effect | Recovery |
|---|---|---|
| Crash before a change file's rename | A temp dotfile; no change | None needed; readers ignore dotfiles |
| Crash after a rename or a merge, before the index update | The index lacks those changes | The next refresh ingests them |
| Crash during the sync commit | No commit, or a stale git `index.lock` | Files stay pending and the next sync commits them; a stale `index.lock` is reported |
| Index corrupt, or its schema changed | Queries fail or return stale data | Drop the index and rebuild it from the change files |
| Disk full | The write fails before the rename | Error to the caller; nothing partial on disk; the index transaction rolls back |
| Lock busy for too long | Writers wait | A timeout error naming the holder (pid, command, start time); never empty results |
| Network down, or authentication fails | Fetch or push fails | Local work continues; status shows the last fetch time; sync again later |
| Git or `ssh` hangs, or wants a password with no terminal | Sync would wait forever | Git runs non-interactively and is killed on timeout; the lock is not held meanwhile; sync reports the failure |
| Push rejected again and again | Local commits stay unpushed | Up to 5 fetch, merge and push rounds, then a report; the next sync continues |
| Remote rewritten or force-pushed | Incoming files deleted, or no merge base | No merge; report; local data intact; fix the remote |
| Invalid or modified local change file | The project does not open | `matyan doctor`; restore the file from git or from another replica |
| Incoming invalid file | No merge | Report each path and reason; fix the remote |
| Incoming change with a newer `v` | No merge; the local project stays open | Upgrade Matyan, then sync |
| A clock far ahead on one machine | A warning; its writes win races; leases misjudged (Unresolved, item 4) | Fix the clock; write the affected values again |
| Concurrent edits on two machines | A semantic conflict in the inbox | Resolve it, or keep the automatic result |

## Trade-offs

- **Add-only files or a smaller repo.** Merges never conflict and every change can be audited, but history only grows ([ADR-0004](../adr/0004-change-files.md), [ADR-0018](../adr/0018-no-compaction-in-v1.md)).
- **Fail closed or stay available.** One bad file blocks a project on that machine, in exchange for never working on a wrong state ([ADR-0009](../adr/0009-validity-gate.md)). Newer-version data blocks only sync, not the local project ([ADR-0014](../adr/0014-format-versioning.md)).
- **No daemon or pushed updates.** No IPC, lifecycle or version skew, but each process checks for changes itself, nothing watches views, and there is no auto-sync yet ([ADR-0003](../adr/0003-no-daemon-in-v1.md)).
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
| Process model | No daemon; a file lock | A daemon per machine; an optional daemon | [ADR-0003](../adr/0003-no-daemon-in-v1.md) |
| Storage unit | One content-addressed change per file | One op per file; JSONL files; git objects; Automerge | [ADR-0004](../adr/0004-change-files.md) |
| Clock skew | Accept and warn | Reject or clamp future times | [ADR-0005](../adr/0005-hybrid-logical-clock.md) |
| Causality | Bounded `seen` per replica | `prev` pointers; per-actor version vectors; git ancestry; a full `seen` | [ADR-0006](../adr/0006-causality-with-seen-vectors.md) |
| Description merge | Line-based `merge3` | A text CRDT; last writer wins | [ADR-0007](../adr/0007-merge-rules.md) |
| Conflicts | Derived by the fold; merge and flag | Sync stops; conflict records written by clients | [ADR-0008](../adr/0008-semantic-conflicts-and-inbox.md) |
| Invalid data | Fail closed | Quarantine, read-only or read-write | [ADR-0009](../adr/0009-validity-gate.md) |
| Manifest | `.matyan.toml` | `matyan.toml`; JSON; YAML | [ADR-0010](../adr/0010-manifest.md) |
| State location | The common git directory | Per worktree; under `~/.matyan/` by path | [ADR-0011](../adr/0011-local-state-layout.md) |
| Views | Markdown, hash check before each command | JSON; a file watcher; a check at sync | [ADR-0012](../adr/0012-generated-views.md) |
| Human UI | TUI | Web board; both | [ADR-0013](../adr/0013-human-ui-tui.md) |
| Versioning | Per-change `v`; gate at the merge | Project version with rewrites; unknown ops as no-ops; best effort | [ADR-0014](../adr/0014-format-versioning.md) |
| Ticket IDs | Prefix plus 5 random characters | Counters; hash-derived IDs; longer IDs | [ADR-0015](../adr/0015-ticket-ids.md) |
| Index | SQLite | An in-memory fold; a pure-Rust store | [ADR-0016](../adr/0016-sqlite-index.md) |
| Trust | First use, per project | None; per version of the context | [ADR-0017](../adr/0017-trust.md) |
| Compaction | None in v1 | Snapshots; history rewrite; partial clones | [ADR-0018](../adr/0018-no-compaction-in-v1.md) |
| Code layout | A seven-crate workspace | One crate; many tiny crates | [ADR-0019](../adr/0019-workspace-layout.md) |
| Sync | `git` CLI, merge, a short lock | A git library; rebase; a lock for the whole sync | [ADR-0020](../adr/0020-sync-procedure.md) |
| Agent tools | Twelve tools over MCP and the CLI, with guards | MCP only; CLI only; more MCP tools | [ADR-0021](../adr/0021-mcp-tool-surface.md) |

## Unresolved

1. **Approval of the proposed ADRs.** All except 0001, 0013 and 0016 are proposed, and the human may veto any of them. Owner: T-0012.
2. **What "no sql lite is ok" meant.** Read as "SQLite is OK". If it meant "no SQLite", the index changes. Owner: [ADR-0016](../adr/0016-sqlite-index.md).
3. **Brief edits.** The brief still describes a daemon (section 4, Runtime), an actor-ID tie-break (section 4, Storage), MCP as the agents' only interface (section 1) and a `daemon.md` spec (Phase 2). Editing it needs the human's approval. Owner: T-0012, with [ADR-0003](../adr/0003-no-daemon-in-v1.md), [ADR-0005](../adr/0005-hybrid-logical-clock.md) and [ADR-0021](../adr/0021-mcp-tool-surface.md).
4. **Clock skew and leases** ([prior-art.md](prior-art.md), finding F3). One change stamped far in the future pulls every replica's HLC forward, and leases computed in HLC time then last far too long. Proposed fix, to decide before M4: "claimed right now" uses the local time at which this replica first stored the holder's last claim change, plus the lease; and a change more than 10 minutes ahead raises a clock-skew item in the inbox. The deterministic fold does not change. Owner: [ADR-0005](../adr/0005-hybrid-logical-clock.md), [ADR-0007](../adr/0007-merge-rules.md).
5. **How branch-mode data reaches the disk.** A registered `git worktree` or plumbing with a private index ([prior-art.md](prior-art.md), finding F4). Owner: [ADR-0011](../adr/0011-local-state-layout.md), runtime.md.
6. **Gate scope outside `ops/`.** ADR-0009 refuses every incoming path that is not the addition of a valid change file. format.md section 10 only forbids changes to existing files under `ops/`, and section 3 reserves other names for later versions. The texts must be aligned. Owner: [ADR-0009](../adr/0009-validity-gate.md).
7. **A lock around git.** Two syncs of one replica at once, and syncs of several projects that share one clone in repo mode, need a lock around git commands. Owner: [ADR-0020](../adr/0020-sync-procedure.md), runtime.md.
8. **Checks that grow with history.** Validating every file at open and hashing every view before each command both grow with the data. They need incremental versions (git status, the index's list of validated files, file timestamps). Owner: [ADR-0009](../adr/0009-validity-gate.md), [ADR-0012](../adr/0012-generated-views.md), runtime.md.
9. **Stale views.** `.generated.json` doesn't record the generated field values, so a hand edit can't be diffed correctly, and a scalar edited in a stale view would overwrite a newer value. The proposed fix in [ADR-0012](../adr/0012-generated-views.md) needs a change to format.md section 12.
10. **Guards in the specs.** `if_rev` and `if_status` are decided but not yet in mcp.md or the CLI spec, and "revision" needs a definition (for example the ticket's `updated` HLC). Owner: [ADR-0021](../adr/0021-mcp-tool-surface.md).
11. **Replica identity.** A state directory copied to another machine at the same path keeps its replica ID. Binding the ID to the machine name too would close this. Owner: [ADR-0006](../adr/0006-causality-with-seen-vectors.md).
12. **Agent permissions on conflicts.** In v1 agents may resolve conflicts. A project setting could restrict them to proposing a fix through `ask_human`. Owner: [ADR-0008](../adr/0008-semantic-conflicts-and-inbox.md).
13. **Remote choice and git timeouts.** Which remote sync uses when there are several, and the timeout values for network git commands. Owner: [ADR-0020](../adr/0020-sync-procedure.md), runtime.md.
14. **Commit-trailer links.** How `Ticket: <id>` trailers in code commits become `commit:` links: a git hook, or a scan during sync. No ADR yet. Owner: milestone M4.
15. **Gaps in format.md.** The candidate order of `delete` conflicts versus the conflict ID formula; the ID of `cycle` conflicts; temp dotfiles under `ops/`; whether the counter in a file name must match the HLC; splitting `repo:` values whose URL contains `#`. Owner: format.md.
16. **Toolchain details.** aarch64 Linux builds, binary size, and whether the bundled SQLite enables FTS5. Owner: [ADR-0001](../adr/0001-rust-and-toolchain.md), [ADR-0016](../adr/0016-sqlite-index.md).
17. **License.** MIT stays unless the human prefers "MIT OR Apache-2.0". Owner: [ADR-0002](../adr/0002-mit-license.md).
