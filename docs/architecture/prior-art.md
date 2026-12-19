# Prior art: git-backed and agent-focused trackers

Task [T-0003](../../tasks/T-0003-prior-art-survey.md). **All links checked 2026-12-20.** Sources are the projects' own docs, source files and issue trackers. Where something could not be verified, the text says so. "D*n*" refers to Matyan's fast-track decisions (D1–D18, listed in T-0003's brief; ADRs pending).

## Summary

1. **Beads already tried Matyan's storage design and dropped it.** It used JSONL in git, a SQLite cache, a daemon, and a sync branch in a hidden worktree under `.git/`. Users hit merge conflicts, daemon trouble and many worktree bugs. Beads replaced all of it with Dolt ([CHANGELOG 0.50.0](https://github.com/gastownhall/beads/blob/main/CHANGELOG.md)). Matyan's add-only files avoid the conflict part. The worktree and lock lessons still apply (D3, D11).
2. **Agents are moving from MCP to the CLI.** Backlog.md 2.0 (released 2026-12-19) removed its MCP server ([MIGRATING-TO-2.0.md](https://github.com/MrLesk/Backlog.md/blob/main/MIGRATING-TO-2.0.md)). Beads tells agents to "Prefer CLI + hooks" and puts MCP's context cost at 10–50k tokens, against 1–2k for the CLI ([mcp-server.md](https://github.com/gastownhall/beads/blob/main/docs/integrations/mcp-server.md)).
3. **Lost updates on a single machine are the most common real-world bug.** Agents read a ticket, then write blindly over a newer value ([Beads CAS proposal](https://github.com/gastownhall/beads/blob/main/PROPOSAL-cas-conditional-update.md), [#3575](https://github.com/gastownhall/beads/issues/3575)). D6 only detects concurrency *between* replicas.
4. **Op-based trackers order by causality before clocks.** git-bug orders by the DAG first and refuses implausible clock jumps ([data-model.md](https://github.com/git-bug/git-bug/blob/trunk/doc/design/data-model.md), [clock.go](https://github.com/git-bug/git-bug/blob/trunk/entity/dag/clock.go)). Matyan's D5 has no rule for an HLC far in the future.
5. **Conflict handling that blocks sync and resolves whole rows hurts users** (Beads `bd sync` exit 2, `--ours/--theirs` replacing the whole row). This confirms D8. Resolution must work per field.

## At a glance

| | Beads (1.4) | Backlog.md (2.0) | git-bug | Radicle COBs | git-appraise | Fossil tickets |
|---|---|---|---|---|---|---|
| Unit stored | Dolt SQL rows (formerly JSONL lines) | one Markdown file per task | one commit per edit session | one commit per change | one JSON line in a git note | one hashed artifact per change |
| Location | `refs/dolt/data` on the git remote | `backlog/` on code branches | `refs/bugs/<id>` | `refs/cobs/<type>/<id>`, per peer | `refs/notes/devtools/*` | Fossil repository |
| Order | Dolt 3-way cell merge | per-field wall-clock time | DAG + Lamport, then pack hash | DAG topological, then hash | wall-clock time | wall-clock time |
| Conflicts shown | yes; sync halts | git text conflicts | no | possible per type; issues: no | no | not documented |
| IDs | random hash, 3–8 chars | sequential `TASK-N` | hash of first op | content address | commit hash | 40-hex |
| Agent surface | CLI + hooks; Python MCP | CLI only | none official | none | none | none |

---

## 1. Beads (closest competitor)

[gastownhall/beads](https://github.com/gastownhall/beads), formerly `steveyegge/beads` (the old URL redirects). MIT license, Go, version 1.4.0 ([README](https://github.com/gastownhall/beads/blob/main/README.md)).

**History.** This is the most useful part for Matyan, so it comes first. All versions are from the [CHANGELOG](https://github.com/gastownhall/beads/blob/main/CHANGELOG.md).

- **0.9 to 0.49 (Oct 2025 to Feb 2026).** "Issues stored as JSONL in `.beads/`", a "SQLite local cache for speed" and a "background daemon for auto-sync" ([README v0.40.0](https://github.com/gastownhall/beads/blob/v0.40.0/README.md)).
- **0.20.** Hash-based IDs replaced sequential ones to stop collisions between clones.
- **0.22.** Beads added a git merge driver for `issues.jsonl` that did a field-level 3-way merge. The maintainer later wrote: "Our 3-way merging had a lot of really awful bugs until version v0.24.1" ([#158](https://github.com/gastownhall/beads/issues/158)).
- **Sync-branch mode (seen in issues on 0.30 to 0.49).** Ticket data went to its own branch, checked out in a hidden worktree under `.git/beads-worktrees/<branch>` ([#1344](https://github.com/gastownhall/beads/issues/1344), [#807](https://github.com/gastownhall/beads/issues/807)). This is essentially D11.
- **0.50 (2026-02-14).** Dolt became the default. The release notes list "Removed daemon/RPC subsystem … (~19,663 lines)" and "Removed JSONL sync layer".
- **0.58.** The SQLite backend was removed.
- **1.0 (2026-04-02).** Embedded Dolt became the default on every platform. The current docs say: "No `beads-sync` Git branch … or beads-managed Git worktree is required" ([protected-branches.md](https://github.com/gastownhall/beads/blob/main/docs/reference/protected-branches.md)).

**Data model.** An issue ("bead") has a status, priority, type, assignee, labels, comments and notes. Dependencies are typed edges. `blocks`, `parent-child` and `conditional-blocks` affect `bd ready`; others, such as `discovered-from`, are annotations only. Cycles are rejected at write time ([dependencies.md](https://github.com/gastownhall/beads/blob/main/docs/core-concepts/dependencies.md)). Children get IDs like `bd-a3f8.1`, and "Children auto-increment" ([hash-ids.md](https://github.com/gastownhall/beads/blob/main/docs/core-concepts/hash-ids.md)).

**Storage.** Data lives in Dolt, a SQL database with version control. Embedded mode keeps it in `.beads/embeddeddolt/` with a single writer behind a file lock; server mode allows several writers ([dolt.md](https://github.com/gastownhall/beads/blob/main/docs/architecture/dolt.md)). History is pushed to `refs/dolt/data` on the code repo's remote. `.beads/issues.jsonl` is now just an export, "not the source of truth or a backup" ([sync-concepts.md](https://github.com/gastownhall/beads/blob/main/docs/core-concepts/sync-concepts.md)).

**Merge and conflicts.** Dolt does a 3-way merge cell by cell. `bd sync` settles some cases automatically: "machine-local metadata, audit-only dependency rows, and last-write-wins on issue cells". For everything else, "it halts before recomputing or pushing and exits 2", and later runs keep halting until an operator resolves it ([sync.md](https://github.com/gastownhall/beads/blob/main/docs/cli-reference/sync.md)).

**Conflict UX.** `bd conflicts list | show | resolve` ([conflicts.md](https://github.com/gastownhall/beads/blob/main/docs/cli-reference/conflicts.md)):
- `show` lists each conflicted issue and only the fields that differ, side by side.
- `resolve <id> --ours | --theirs`, or `--all`, picks a side. This "replaces the entire row", so the runbook says to "save any edits you need from the other side" and reapply them by hand. It also says to pause writers and back up first ([merge-conflicts.md](https://github.com/gastownhall/beads/blob/main/docs/recovery/merge-conflicts.md)).
- Resolving row by row fails when one side deleted the row.

**Sync.** Sync is explicit: `bd dolt push` / `bd dolt pull`, or `bd sync`, which pulls, checks for conflicts, recomputes `is_blocked` and pushes with bounded retries. Exit codes 0 to 4 separate success, error, conflict, a transient failure and a stuck state ([sync.md](https://github.com/gastownhall/beads/blob/main/docs/cli-reference/sync.md)). The MCP server has no sync tool ([mcp-server.md](https://github.com/gastownhall/beads/blob/main/docs/integrations/mcp-server.md)).

**IDs.** An ID is the prefix plus a hash of the title, description, creator, timestamp and a retry counter. The length grows from 3 to 8 characters as the local database grows, keeping the estimated collision chance under 25% by default. Uniqueness is "checked … in the local database" only ([hash-ids.md](https://github.com/gastownhall/beads/blob/main/docs/core-concepts/hash-ids.md), [adaptive-ids.md](https://github.com/gastownhall/beads/blob/main/docs/core-concepts/adaptive-ids.md)). `bd comment` and `bd delete` accept only full IDs, so a prefix match can't land a write on the wrong issue ([hash-ids.md](https://github.com/gastownhall/beads/blob/main/docs/core-concepts/hash-ids.md)).

**Agent integration.** Agents use the CLI first ([ide-setup.md](https://github.com/gastownhall/beads/blob/main/docs/getting-started/ide-setup.md)):
- `bd prime` prints about 1–2k tokens of workflow context. A Claude Code SessionStart hook runs it; the hook "fires … again after context compaction".
- `bd setup <agent>` writes a managed section into AGENTS.md or CLAUDE.md, with version markers.
- `bd remember` and `bd recall` store project memory ([README](https://github.com/gastownhall/beads/blob/main/README.md)).
- Claims: `bd update --claim` is atomic. A claim has a lease that `bd heartbeat` keeps alive; `bd reclaim` returns expired claims to the queue ([coordination.md](https://github.com/gastownhall/beads/blob/main/docs/multi-agent/coordination.md)).
- A Python MCP server (`beads-mcp`) wraps the CLI for clients that can't run a shell ([mcp-server.md](https://github.com/gastownhall/beads/blob/main/docs/integrations/mcp-server.md)).

**Known problems reported by users:**
- **JSONL in git.** One reporter saw sync trouble, corruption and merge conflicts while running many agent containers: "The `issues.jsonl` representation does not seem great for having agents handle these." Several users moved to forks that store Markdown files (minibeads, beans). The issue was closed with "Merge conflicts are handled through Dolt" ([#158](https://github.com/gastownhall/beads/issues/158)).
- **Daemon.** "Daemon took too long to start (>5s). Running in direct mode" ([#1344](https://github.com/gastownhall/beads/issues/1344)). One user lost hours to SQLite and daemon problems and listed about 9.5 hours of setup and repair work in total ([#2938](https://github.com/gastownhall/beads/issues/2938)).
- **Hidden sync worktree.**
  - `fatal: 'main' is already checked out at '.git/beads-worktrees/main'` ([#807](https://github.com/gastownhall/beads/issues/807), [#923](https://github.com/gastownhall/beads/issues/923)).
  - In a bare repo with several worktrees, each worktree got its own sync worktree, so issues were not shared ([#785](https://github.com/gastownhall/beads/issues/785), [#639](https://github.com/gastownhall/beads/issues/639)).
  - `core.sparseCheckout` leaked into the main worktree's config ([#886](https://github.com/gastownhall/beads/issues/886)), and the data file showed as modified after every command ([#1020](https://github.com/gastownhall/beads/issues/1020)).
  - `bd sync` failed and suggested running `bd sync` ([#532](https://github.com/gastownhall/beads/issues/532)).
- **Locks.**
  - A read-only `bd show` held the database lock for 5h42m ([#8682](https://github.com/gastownhall/beads/issues/8682)).
  - `bd` kept the lock while it waited on a stuck `git`/`ssh` child process; one push held it for 8h53m ([#7989](https://github.com/gastownhall/beads/issues/7989)).
  - When the lock was busy, `bd list` returned an empty list instead of an error ([#1773](https://github.com/gastownhall/beads/issues/1773)).
- **Lost writes.**
  - The automatic last-write-wins merge during sync drops one clone's own comment (still open, [#7757](https://github.com/gastownhall/beads/issues/7757)).
  - Rapid `--append-notes` calls silently lost notes ([#3964](https://github.com/gastownhall/beads/issues/3964)).
  - Two agents both claimed one task overnight and opened duplicate PRs. It was fixed with a compare-and-set on a row lock ([#3575](https://github.com/gastownhall/beads/issues/3575)).
  - A design doc found that the most common bug in a fleet of agent scripts is "check-then-act on `bd` assignee/status", and proposes `--if-assignee` / `--if-status` guards ([PROPOSAL-cas-conditional-update.md](https://github.com/gastownhall/beads/blob/main/PROPOSAL-cas-conditional-update.md)).
- **Silent failure.** Embedded mode stops creating commits, yet `bd dolt push` still reports "Push complete" (still open, [#5433](https://github.com/gastownhall/beads/issues/5433)).
- **Migrations.** One migration makes a store impossible to merge with clones that have commits it hasn't pulled, "unresolvable by --ours or --theirs" (still open, [#6727](https://github.com/gastownhall/beads/issues/6727)). Before a migration, you must stop all clients and upgrade them all ([README](https://github.com/gastownhall/beads/blob/main/README.md), "Schema Version Guard").
- **Discovery.** An empty store in a linked worktree permanently hid the main repo's database ([#6552](https://github.com/gastownhall/beads/issues/6552)).
- **Speed and stability.** `bd ready` took about 5 s with 132 issues in the JSONL era ([#243](https://github.com/gastownhall/beads/issues/243)). Some users found the move to Dolt "pretty much made beads unusable" ([#2573](https://github.com/gastownhall/beads/issues/2573)).

## 2. Backlog.md

[MrLesk/Backlog.md](https://github.com/MrLesk/Backlog.md). MIT license, TypeScript. [v2.0.0](https://github.com/MrLesk/Backlog.md/releases/tag/v2.0.0) was released on 2026-12-19.

**Data model.** One Markdown file per task, with YAML frontmatter: status, assignees, labels, priority, type, dependencies, parent, acceptance criteria, definition of done, plan, notes and a final summary ([CLI-INSTRUCTIONS.md](https://github.com/MrLesk/Backlog.md/blob/main/CLI-INSTRUCTIONS.md)). It also stores docs, decisions (ADRs), drafts and milestones ([README](https://github.com/MrLesk/Backlog.md/blob/main/README.md)).

**Storage.** Task files live on the code branches, named `backlog/tasks/<id> - <Title>.md` ([example folder](https://github.com/MrLesk/Backlog.md/tree/main/backlog/tasks)). Finished tasks move to `backlog/completed/` and cancelled ones to `backlog/archive/` ([README](https://github.com/MrLesk/Backlog.md/blob/main/README.md)).

**Merge and conflicts.** Merging is plain git text merging. Reads combine local branches, linked worktrees (including uncommitted files) and fetched `origin` branches. "Changes to status, assignees and labels have independent times in `field_updated_at`. Other task content comes from one version … Clock differences can affect the order" ([CLI-INSTRUCTIONS.md](https://github.com/MrLesk/Backlog.md/blob/main/CLI-INSTRUCTIONS.md)).

**Conflict UX.** There is no conflict view; conflicts are git's text conflicts. For duplicate IDs, the maintainers plan "deterministic backlog doctor diagnosis and repair" and refusing ambiguous lookups ([#711](https://github.com/MrLesk/Backlog.md/issues/711)). Claims use a guard: assigning a task that already has an assignee "stops before applying the edit". To take it anyway, you repeat the command with `--take-over` and the revision Backlog printed ([CLI-INSTRUCTIONS.md](https://github.com/MrLesk/Backlog.md/blob/main/CLI-INSTRUCTIONS.md)). A "Waiting for you" inbox collects agent questions (`backlog task ask`), proposed decisions and drafts, and an answer can be promoted to an ADR ([README](https://github.com/MrLesk/Backlog.md/blob/main/README.md)).

**Sync.** The user runs git. Backlog fetches `origin` on reads, about once a minute in live views, and requests a fresh check before allocating an ID or changing an assignment. Even so, "Independent clones cannot guarantee exclusive ownership" ([CLI-INSTRUCTIONS.md](https://github.com/MrLesk/Backlog.md/blob/main/CLI-INSTRUCTIONS.md)).

**IDs.** Sequential `TASK-N`, with a configurable prefix. A user reported that `max + 1` "cannot be made safe" across clones and collided twice in production. The maintainer replied: "We are keeping incremental numeric task IDs" ([#711](https://github.com/MrLesk/Backlog.md/issues/711)).

**Agent integration.** "Backlog.md 2.0 removes the Model Context Protocol (MCP) server." Agents now run the CLI and `backlog agent-instructions`, and the maintainers report: "In our tests, working with agents was much smoother than with either the 1.x CLI or MCP" ([MIGRATING-TO-2.0.md](https://github.com/MrLesk/Backlog.md/blob/main/MIGRATING-TO-2.0.md)). `--json` works on list, view and search ([README](https://github.com/MrLesk/Backlog.md/blob/main/README.md)).

**Known problems reported by users:**
- IDs collide across clones ([#711](https://github.com/MrLesk/Backlog.md/issues/711)) and are reissued after archiving ([#997](https://github.com/MrLesk/Backlog.md/issues/997), [#1052](https://github.com/MrLesk/Backlog.md/issues/1052), [#1208](https://github.com/MrLesk/Backlog.md/issues/1208)).
- The title is part of the file name, so editing a title with a non-ASCII character left two files with the same ID ([#1178](https://github.com/MrLesk/Backlog.md/issues/1178)).
- Duplicate IDs make lists fail ([#1146](https://github.com/MrLesk/Backlog.md/issues/1146)) or make the browser view refetch endlessly ([#1301](https://github.com/MrLesk/Backlog.md/issues/1301)).
- Scanning 564 branches took 15–20 s on every board open ([#183](https://github.com/MrLesk/Backlog.md/issues/183)).
- The MCP server wrote into the main checkout instead of the agent's worktree ([#558](https://github.com/MrLesk/Backlog.md/issues/558)).
- Users built claims stored in git in a fork ([#1063](https://github.com/MrLesk/Backlog.md/issues/1063)).

## 3. git-bug

[git-bug/git-bug](https://github.com/git-bug/git-bug). GPL-3.0 license, Go.

**Data model.** An entity (a bug, an identity and so on) is "a series of edit `Operation`s" applied in order to an empty state, explicitly in the style of op-based CRDTs. An op has a type, an author, a timestamp, Lamport times, a random nonce and its payload ([data-model.md](https://github.com/git-bug/git-bug/blob/trunk/doc/design/data-model.md)).

**Storage** ([data-model.md](https://github.com/git-bug/git-bug/blob/trunk/doc/design/data-model.md), [operation_pack.go](https://github.com/git-bug/git-bug/blob/trunk/entity/dag/operation_pack.go), [bug.go](https://github.com/git-bug/git-bug/blob/trunk/entities/bug/bug.go)):
- One edit session is an `OperationPack`, a JSON array of ops stored in a blob.
- The blob sits in a git tree, with attached media and the clocks and format version encoded as tree entry names (`create-clock-14`, `edit-clock-137`, `version-N`).
- Each pack is one commit; the commits form a chain under `refs/bugs/<id>`.
- The cache, clocks and a SQLite index live in `.git/git-bug` and can be rebuilt ([architecture.md](https://github.com/git-bug/git-bug/blob/trunk/doc/design/architecture.md)).

**Merge and conflicts.** Concurrent edits are joined by a merge commit, so each entity is a DAG. Ops are ordered by the DAG and Lamport clocks, and concurrent ones by "the lexicographic order of the OperationPack's identifier". A pack whose clocks contradict the DAG is refused. The rationale: "you can't rely on the time provided by other people … for anything other than just display" ([data-model.md](https://github.com/git-bug/git-bug/blob/trunk/doc/design/data-model.md)). A clock that jumps by more than 1,000,000 is rejected as "likely an attack" ([clock.go](https://github.com/git-bug/git-bug/blob/trunk/entity/dag/clock.go), [entity.go](https://github.com/git-bug/git-bug/blob/trunk/entity/dag/entity.go)).

**Conflict UX.** None found. The CLI's [man pages](https://github.com/git-bug/git-bug/tree/trunk/doc/man) list no conflict command, and the order is applied silently.

**Sync.** `git bug push` and `git bug pull` ([man pages](https://github.com/git-bug/git-bug/tree/trunk/doc/man)).

**IDs.** An entity's ID is the "hash of the first Operation". It is shown as 7 characters, and any unambiguous prefix is accepted ([data-model.md](https://github.com/git-bug/git-bug/blob/trunk/doc/design/data-model.md)).

**Versioning.** Each entity's tree carries a format version; a mismatch is an error ([operation_pack.go](https://github.com/git-bug/git-bug/blob/trunk/entity/dag/operation_pack.go)). An op of an unknown *type* is kept verbatim and applied as a no-op ([op_unknown.go](https://github.com/git-bug/git-bug/blob/trunk/entity/dag/op_unknown.go)).

**Agent integration.** No MCP server. A request for an "official skill for AI agents" is open ([#1746](https://github.com/git-bug/git-bug/issues/1746)).

**Known problems reported by users:**
- A running UI held the repo lock for its whole lifetime, blocking other commands: "git bug is great for agentic development but this lock holds it back". Now fixed ([#1556](https://github.com/git-bug/git-bug/issues/1556)).
- Listing 1,000 bugs took about 26 s, because `ls` rebuilt every bug from its ops ([#98](https://github.com/git-bug/git-bug/issues/98)).
- 10k bugs with 100k ops took 161 MB before `git gc` and 21 MB after; building the cache took 40 s ([#5](https://github.com/git-bug/git-bug/issues/5#issuecomment-420689243)).
- Locating `.git/git-bug` with `--show-toplevel` failed in bare repos; the suggested fix was `git rev-parse --git-path` ([#178](https://github.com/git-bug/git-bug/issues/178)).
- go-git rewrote `.git/config` and lost its comments ([#1022](https://github.com/git-bug/git-bug/issues/1022)).

## 4. Radicle collaborative objects (COBs)

[heartwood](https://github.com/radicle-dev/heartwood) (a GitHub mirror), Rust, Apache-2.0 according to GitHub.

**Data model.** "Collaborative objects are graphs of CRDTs" ([radicle-cob lib.rs](https://github.com/radicle-dev/heartwood/blob/main/crates/radicle-cob/src/lib.rs)). The built-in types are issue, patch and identity ([protocol guide](https://radicle.dev/guides/protocol)). A change (`Op`) holds `actions: NonEmpty<A>` together with an author, timestamp, parents and identity ([op.rs](https://github.com/radicle-dev/heartwood/blob/main/crates/radicle/src/cob/op.rs)). That is 1..n actions applied together, the same shape as a Matyan change.

**Storage.** One git commit per change, under `refs/cobs/<type>/<object-id>` (for example `refs/cobs/xyz.radicle.patch/<id>`). Each peer is "the sole owner and writer" of its own namespace `refs/namespaces/<nid>/…`, and its refs are signed under `refs/rad/sigrefs` ([protocol guide](https://radicle.dev/guides/protocol)). The guide doesn't say outright that COB refs sit inside each peer's namespace; that is my reading.

**Merge and conflicts.** On sync, peers' commit graphs are "simply _unioned_". State is a fold in topological order, and concurrent changes can be ordered by commit hash. "A COB may be configured to treat this as a _conflict_ which can be bubbled up to the user" ([protocol guide](https://radicle.dev/guides/protocol)). During evaluation, a branch is pruned if its signature is invalid or one of its changes fails to apply ([change_graph.rs](https://github.com/radicle-dev/heartwood/blob/main/crates/radicle-cob/src/change_graph.rs)).

**Conflict UX for issues.** The issue type ignores the set of concurrent changes (an unused `_concurrent` parameter). `Label` and `Assign` replace the whole set ([issue.rs](https://github.com/radicle-dev/heartwood/blob/main/crates/radicle/src/cob/issue.rs)), so when two peers edit labels at once, one side's set wins whole.

**IDs.** An object ID is the object's content address ([lib.rs](https://github.com/radicle-dev/heartwood/blob/main/crates/radicle-cob/src/lib.rs)).

**Sync and agents.** Sync runs over Radicle's peer-to-peer network ([protocol guide](https://radicle.dev/guides/protocol)). I found no agent integration.

## 5. git-appraise

[google/git-appraise](https://github.com/google/git-appraise). Apache-2.0 license, archived (read-only).

Code-review data lives in git notes under `refs/notes/devtools/{reviews,discuss,ci,analyses}`. "Each item stored is written as a single line of JSON … This allows the git notes to be automatically merged using the 'cat_sort_uniq' strategy" ([README](https://github.com/google/git-appraise)).

An update appends a new line. The current version is the latest by timestamp, with ties broken by position. An optional `"v"` field versions each item and defaults to 0. Pulls merge automatically, and there is no conflict UX.

For Matyan, this is the same add-only, union-merge idea as D4, but at line granularity instead of file granularity, and ordered by the wall clock.

## 6. Fossil tickets

Every ticket change is an artifact named by the hash of its content. It holds D (time), K (ticket ID, 40 hex characters), J (field and value), U (user) and Z (checksum) cards. A J card whose field name starts with `+` appends to the value; otherwise it replaces it ([fileformat.wiki §2.5](https://fossil-scm.org/home/doc/trunk/www/fileformat.wiki)).

The TICKET and TICKETCHNG tables are derived data: they "can always be reconstructed from the ticket change artifacts" and are rebuilt when new artifacts arrive. Changes apply "in time stamp order", and "only the low-level ticket change artifacts are synced" ([tickets.wiki](https://fossil-scm.org/home/doc/trunk/www/tickets.wiki)). The docs describe no conflict UX.

For Matyan, this is the D4 + D17 model (immutable, hashed change records plus a disposable SQL index), ordered by the wall clock.

## 7. git-issue (dspinellis), briefly

[dspinellis/git-issue](https://github.com/dspinellis/git-issue). GPL-3.0 license, shell.

Data lives in `.issues/`, which is its own git repo. Each issue is a directory `issues/xx/<sha>/` holding one *mutable* file per field (`description`, `tags`, `milestone`, …) plus a `comments/` directory with one file per comment. The ID is the SHA of the issue's first commit ([README](https://github.com/dspinellis/git-issue)).

Two people editing the same field file get an ordinary git conflict. Comments stored as separate files merge cleanly; mutable field files do not.

## 8. Automerge, as an alternative storage format

[automerge/automerge](https://github.com/automerge/automerge) (Rust core, MIT).

**Format.** A change records its actor, sequence number, start op, time, message, and "dependencies" as hashes of earlier changes. Its ID is the SHA-256 of its binary form. A document is a compressed, columnar change graph with sorted heads ([binary format spec](https://automerge.org/automerge-binary-format-spec/)).

**Conflicts.** For concurrent writes to one property, Automerge picks a deterministic winner by op ID ("not a wall clock time") and keeps the losing values, readable through `getConflicts`. Concurrent text edits are interleaved deterministically ([conflicts](https://automerge.org/docs/reference/documents/conflicts/)).

**For Matyan:**
- It would bring a real text CRDT for descriptions, replacing D7's 3-way merge, and a ready sync protocol.
- Against it: the files are binary, so they can't be grepped or reviewed in git (D4, D12). Validating them (D9) needs the library. A second, compatible implementation, the Phase 2 goal, would have to reimplement Automerge's format. Matyan would still need its own inbox (D8).
- **Recommendation:** don't adopt it. Borrow two ideas: hash-linked dependencies, and treating a conflict as "several concurrent values, each not seen by the other" (see F3 and F6).

---

## Copy

1. **Immutable change records named by content hash, plus a disposable index rebuilt from them** (Fossil, git-bug, Radicle). Confirms **D4, D17**.
2. **A change is 1..n ops applied as a unit, and an invalid change is rejected as a unit** (Radicle `actions: NonEmpty`, git-bug `OperationPack`). Confirms **D4, D9**.
3. **Comments, notes and the work log as separate append-only records**, never a field that gets rewritten. Beads lost comments and notes that were stored as row data ([#7757](https://github.com/gastownhall/beads/issues/7757), [#3964](https://github.com/gastownhall/beads/issues/3964)). Confirms **D7**.
4. **Random IDs, never sequential, and no sequential child IDs either.** Beads switched in 0.20; Backlog.md's sequential IDs collide ([#711](https://github.com/MrLesk/Backlog.md/issues/711)); Beads' children `bd-x.1, .2` auto-increment, which can collide across clones (my inference; not verified). Confirms **D15**.
5. **Writes require full IDs; reads accept an unambiguous prefix** (Beads `bd comment` / `bd delete`; git-bug prefix lookup). Applies to **D15** and the MCP `update`/`comment` tools.
6. **A `prime`-style context command run by a SessionStart hook, which also fires after compaction**, plus a managed AGENTS.md / CLAUDE.md section with version markers (Beads [ide-setup.md](https://github.com/gastownhall/beads/blob/main/docs/getting-started/ide-setup.md), Backlog.md [MIGRATING-TO-2.0.md](https://github.com/MrLesk/Backlog.md/blob/main/MIGRATING-TO-2.0.md)). Applies to MCP `resume` and the agent-ergonomics bar in the brief.
7. **Atomic claim with a lease, heartbeat and reclaim** ([coordination.md](https://github.com/gastownhall/beads/blob/main/docs/multi-agent/coordination.md)). Applies to the **D7** claims rule and MCP `claim`/`release`; the spec should say a repeat claim by the holder renews the lease.
8. **A human inbox for agent questions, with "promote the answer to a decision"** (Backlog.md "Waiting for you"). Applies to `ask_human` and the **D8** inbox.
9. **A conflict view per issue that shows only the fields that differ, side by side** (`bd conflicts show`). Applies to the **D8** TUI.
10. **Machine-readable sync outcomes** (Beads `bd sync` exit codes 0 to 4). Applies to the MCP `sync` tool and CLI.
11. **Check the format version before decoding, and keep unknown op types verbatim as no-ops** (git-bug). Applies to **D14**; see F5.
12. **Locate local state with `git rev-parse --git-common-dir` / `--git-path`, never per worktree** (git-bug [#178](https://github.com/git-bug/git-bug/issues/178), Beads [#6552](https://github.com/gastownhall/beads/issues/6552)). Applies to **D11**.
13. **Repo-supplied files may not set commands or credentials**: Beads says such settings "must come from your shell environment or user configuration, not `.beads/.env`" ([README](https://github.com/gastownhall/beads/blob/main/README.md)). Applies to **D16**.
14. **Validate before accepting**: git-bug refuses clocks that contradict the DAG, and Radicle prunes invalid branches. Confirms **D9**.

## Avoid

1. **One shared, mutable file for all tickets** (Beads `issues.jsonl`, [#158](https://github.com/gastownhall/beads/issues/158)). Confirms **D4**.
2. **Custom git merge drivers.** Every clone has to install one, and Beads' driver was buggy until 0.24.1 ([#158](https://github.com/gastownhall/beads/issues/158)). Add-only files need none (**D4**).
3. **Sync that halts on semantic conflicts, and whole-row ours/theirs resolution** ([sync.md](https://github.com/gastownhall/beads/blob/main/docs/cli-reference/sync.md), [merge-conflicts.md](https://github.com/gastownhall/beads/blob/main/docs/recovery/merge-conflicts.md)). Confirms **D8**; resolution must be per field.
4. **Requiring a background daemon.** Beads removed about 19.7k lines of daemon and RPC code after reports like [#1344](https://github.com/gastownhall/beads/issues/1344). Confirms **D3**.
5. **Holding the project lock during network git or for a UI's whole lifetime, and returning empty results when the lock is busy** (Beads [#7989](https://github.com/gastownhall/beads/issues/7989), [#8682](https://github.com/gastownhall/beads/issues/8682), [#1773](https://github.com/gastownhall/beads/issues/1773); git-bug [#1556](https://github.com/git-bug/git-bug/issues/1556)). Refines **D3**; see F7.
6. **A hidden worktree that checks out a branch someone else needs, or a data directory per worktree** (Beads [#807](https://github.com/gastownhall/beads/issues/807), [#785](https://github.com/gastownhall/beads/issues/785), [#886](https://github.com/gastownhall/beads/issues/886), [#1020](https://github.com/gastownhall/beads/issues/1020)). Applies to **D11**; see F4.
7. **Mutable data, such as the title, in file names** (Backlog.md [#1178](https://github.com/MrLesk/Backlog.md/issues/1178)). **D4** names are fine; **D12** view files must be named by ticket ID only.
8. **Ordering by wall-clock time** (git-appraise, Fossil, Backlog.md `field_updated_at`). Confirms **D5**.
9. **Replacing the whole label set on each edit** (Radicle `Label`). Confirms **D7**'s add-wins set.
10. **Rescanning all history or all branches on every command** (git-bug [#98](https://github.com/git-bug/git-bug/issues/98), Backlog.md [#183](https://github.com/MrLesk/Backlog.md/issues/183)). Applies to **D3** refresh and **D18**; see F7.
11. **Reporting "push complete" without checking the remote ref** (Beads [#5433](https://github.com/gastownhall/beads/issues/5433)). Sync status must compare actual git refs.
12. **Stop-the-world migrations of shared data** (Beads [#6727](https://github.com/gastownhall/beads/issues/6727)). Confirms per-change versions in **D14**.
13. **An MCP server that resolves the project from its own working directory** (Backlog.md [#558](https://github.com/MrLesk/Backlog.md/issues/558)). Applies to **D10**: resolve the project from the client's MCP roots or an explicit parameter, and name the project in every response.
14. **Copying code from GPL-3.0 projects** (git-bug, git-issue) into an MIT project. Applies to **D2**: ideas only.
15. **Compaction that rewrites history with an LLM** (Beads "semantic memory decay", which needed an API key, [#243](https://github.com/gastownhall/beads/issues/243)). Confirms **D18** and the add-only rule.

## Findings that should change Matyan's design

**F1. Make the CLI a first-class agent interface next to MCP** (brief §1, the MCP tool list).
- **Evidence:** Backlog.md 2.0 removed MCP because the CLI worked "much smoother" with agents ([MIGRATING-TO-2.0.md](https://github.com/MrLesk/Backlog.md/blob/main/MIGRATING-TO-2.0.md)). Beads recommends "CLI + hooks" and puts MCP's overhead at 10–50k tokens, against 1–2k ([mcp-server.md](https://github.com/gastownhall/beads/blob/main/docs/integrations/mcp-server.md)).
- **Change:** keep MCP, which MCP-only clients need. Give every MCP tool a CLI twin with the same name and the same `--json` output. Add `matyan prime` for SessionStart and compaction hooks. Measure the token size of the MCP tool *schemas* in CI, not only of the responses.

**F2. Catch stale writes on the same machine** (D6, D8, MCP `update`/`claim`/`release`).
- **Problem:** D6 detects concurrency only between replicas. Agents on one machine write one after another into the same replica, so a write based on a stale read silently wins.
- **Evidence:** this was Beads' most common real bug ([CAS proposal](https://github.com/gastownhall/beads/blob/main/PROPOSAL-cas-conditional-update.md), [#3575](https://github.com/gastownhall/beads/issues/3575)). Backlog.md requires `--take-over <revision>` to replace an assignee.
- **Change:** writes take an optional `base` (the ticket revision the agent read) or field guards (`if_status`, `if_assignee`). They are checked under the project lock, and a mismatch is refused and returns the current value. Across replicas, D6 still applies.

**F3. Make LWW robust to clock skew: causality first, then HLC; bound how far a clock can be pulled forward** (D5, D7).
- **Problem:** D5 never rejects skew. With the standard HLC receive rule, one change stamped far in the future (a bad clock) pulls every replica's clock forward. Leases "evaluated in HLC time" then either all look expired or never expire.
- **Evidence:** git-bug orders by the DAG before clocks ("we inherit the implicit ordering given by the DAG") and rejects clock jumps over 1,000,000 ([data-model.md](https://github.com/git-bug/git-bug/blob/trunk/doc/design/data-model.md), [clock.go](https://github.com/git-bug/git-bug/blob/trunk/entity/dag/clock.go)). Automerge picks the winner among concurrent writes by op ID, not by time ([conflicts](https://automerge.org/docs/reference/documents/conflicts/)). Backlog.md notes "Clock differences can affect the order".
- **Change:**
  1. A replica never moves its own clock more than a maximum drift past its wall clock; the spec sets the value.
  2. The fold picks the LWW winner among the writes that no other write has seen (using D6), and applies (hlc, replica, change) only among those. That candidate set is exactly what D8 needs to raise a conflict.
  3. A change beyond the drift is still valid, so D9 stays deterministic, but it raises a clock-skew item in the inbox.
  4. Lease expiry uses the local wall clock, bounded by the drift.

**F4. Prefer plumbing to `git worktree add` for the hidden data directory** (D11). Medium strength.
- **Evidence:** Beads ran the same layout and hit a branch stuck as "already checked out" ([#807](https://github.com/gastownhall/beads/issues/807)), one data worktree per worktree in bare repos ([#785](https://github.com/gastownhall/beads/issues/785)), and config leaking into the main worktree ([#886](https://github.com/gastownhall/beads/issues/886)). It then dropped the layout ([protected-branches.md](https://github.com/gastownhall/beads/blob/main/docs/reference/protected-branches.md)). Matyan's orphan branch with only data in it avoids the sparse-checkout class of bugs, but not the others.
- **Change:** keep `.git/matyan/data` under `--git-common-dir`, but run git with `GIT_DIR=<common dir>`, `GIT_WORK_TREE=.git/matyan/data` and a private `GIT_INDEX_FILE`, and move `refs/heads/matyan-data` with `commit-tree` and `update-ref`. Nothing then appears in `git worktree list` and no branch is ever checked out. Not tested in a spike. If `git worktree add` stays, `git worktree lock` it and test bare repos.

**F5. Define what the version gate does when a newer Matyan writes first** (D14, D9).
- **Problem:** "refuse newer versions" combined with "don't open a project with invalid op files" means one upgraded machine can lock every older machine out of the project.
- **Evidence:** Beads requires all clients to stop and upgrade ([README](https://github.com/gastownhall/beads/blob/main/README.md)), and its migrations break merging ([#6727](https://github.com/gastownhall/beads/issues/6727)). git-bug separates a hard format version from unknown op types, which it keeps verbatim as no-ops ([operation_pack.go](https://github.com/git-bug/git-bug/blob/trunk/entity/dag/operation_pack.go), [op_unknown.go](https://github.com/git-bug/git-bug/blob/trunk/entity/dag/op_unknown.go)).
- **Change:**
  - Writers stamp each change with the *lowest* version that can express it.
  - Ops marked ignorable are kept, have no effect, and flag the ticket.
  - A must-understand newer change blocks the *merge* of incoming data ("upgrade to sync"), not the opening of the local project.
  - Fail closed for corrupt or tampered files, as D9 says now.

**F6. Keep the "seen" vector bounded** (D6). Medium strength.
- **Problem:** a replica is one local copy of the data. Containers, CI runs and fresh clones each add a replica, and each change's vector grows with every replica ever seen.
- **Evidence:** fleets of agent containers are common ([Beads #158](https://github.com/gastownhall/beads/issues/158)). git-bug, Radicle and Automerge all link changes to their parents by hash ([data-model.md](https://github.com/git-bug/git-bug/blob/trunk/doc/design/data-model.md), [op.rs](https://github.com/radicle-dev/heartwood/blob/main/crates/radicle/src/cob/op.rs), [format spec](https://automerge.org/automerge-binary-format-spec/)), so their size tracks the number of concurrent heads, not every replica ever seen.
- **Change:** limit the vector to replicas that have written to the tickets this change touches (enough for D8), or switch to hashes of the frontier changes.

**F7. Write down D3's lock and refresh rules** (D3, D18). This refines D3 rather than reversing it.
- **Evidence:** Beads [#7989](https://github.com/gastownhall/beads/issues/7989), [#8682](https://github.com/gastownhall/beads/issues/8682) and [#1773](https://github.com/gastownhall/beads/issues/1773); git-bug [#1556](https://github.com/git-bug/git-bug/issues/1556), [#98](https://github.com/git-bug/git-bug/issues/98) and [#5](https://github.com/git-bug/git-bug/issues/5#issuecomment-420689243) (100k ops).
- **Change:**
  1. Hold the lock only around writing changes and refreshing the index; never during fetch or push, and never while a TUI or MCP server is idle.
  2. The lock file names its holder (pid, command, start time).
  3. A busy lock ends in a timeout with an error, never in empty results.
  4. Refresh is O(new files): the index remembers what it has already read, for each month directory and git tree.
  5. Kill git child processes on timeout.
