# Matyan runtime, version 1

> **Status: accepted (2026-12-20; written in the fast track).** How Matyan processes run on one machine and talk to git: process model, local state, discovery, the write and read paths, the SQLite index, locks, the git layer, sync, crash safety and failure modes. "MUST", "SHOULD" and "MAY" are used as in RFC 2119. The data format is in [format.md](format.md); what agents see is in [mcp.md](mcp.md); commands are in [cli.md](cli.md). This document replaces the brief's `daemon.md`.

## 0. No daemon in v1

Version 1 has **no daemon** (decision D3, ADR-0003). Every process (CLI, MCP server, TUI) links the same engine library and coordinates with the others only through files: the change files, a few lock files and the SQLite index. Agents on one machine see each other's writes on their next call, because they read the same files and the same index.

If a daemon is added later, it sits behind the same engine API and keeps the lock protocol of section 8 exactly, so daemon clients and direct clients can run side by side. It would add: file watching (hand-edited views ingested at once, section 15), an auto-sync timer, pushing notices to MCP sessions instead of waiting for their next call, and one long-lived SQLite writer. It would bring an IPC protocol (a Unix socket or named pipe in the lock dir), version checks between client and daemon, and lifecycle rules. Nothing in the data format changes.

## 1. Process model

- **Engine** (`matyan-engine`): opens projects, refreshes, writes, queries, syncs, regenerates views. One process may open several projects; each has its own locks and index connection. The engine never takes a lock it already holds (a second `flock` on another descriptor would block the process on itself); it tracks held locks in memory.
- **MCP server** (`matyan mcp`): one long-lived process per agent session, started by the agent harness over stdio (mcp.md section 1). It finds its project at start, keeps it open, and runs discovery again if the manifest's mtime changed or it disappeared. Tool calls run one at a time. Stdout carries MCP messages only; every git child gets stdin from the null device and piped stdout and stderr, so it can neither read the JSON-RPC stream nor write into it. It exits when stdin closes, without releasing claims.
- **CLI** (`matyan <command>`): one process per command.
- **TUI** (`matyan ui`): long-lived. It runs the per-operation flow below on a 2-second tick and after each action. Sync runs on a background thread. The TUI owns the terminal, so its git commands are always non-interactive (section 9.2).

**Per-operation flow**, for every CLI command, MCP tool call and TUI tick:

1. Open the project (cached in long-lived processes).
2. Ingest hand-edited views (section 15).
3. Refresh (section 6).
4. Run the read or the write (sections 5 and 6).
5. If the index's `seq` moved, regenerate the views of this worktree (section 15).
6. Return the result, with notices (section 14, mcp.md section 4.5).

**Actors** (D21). The MCP server writes as kind `agent`. Its name is `MATYAN_AGENT` if set, else the MCP `clientInfo.name`: characters `/`, `#` and control characters become `-`, it is cut to 64 characters, and it is `agent` when absent. The session is `MATYAN_SESSION`, or else 8 random characters from `0123456789abcdefghjkmnpqrstvwxyz` chosen at process start. The model is `MATYAN_MODEL`, if set. The TUI writes as kind `human`, named by `MATYAN_HUMAN`, then `human` in `config.toml`, then the OS user name, with no session. The CLI writes as kind `agent` when `MATYAN_AGENT` is set or `CLAUDECODE=1` is in the environment (name: `MATYAN_AGENT`, else `claude-code`; session `MATYAN_SESSION`), and otherwise as the human (cli.md section 2). The machine is `MATYAN_MACHINE`, then `machine` in `config.toml`. If neither is set, it is the host name up to the first `.`, lowercased, with characters outside `[a-z0-9-]` replaced by `-`. That value is written into `config.toml` on first use, so it stays stable when the OS renames the host.

## 2. Local state

Nothing in this section is ever committed. **Terms:** the *data dir* holds the project directories (format.md section 3) as plain files. The *git dir* is the repository that stores them. The *lock dir* holds the locks of one data dir. The *state dir* holds one project's index and replica ID.

| Mode | Git dir | Data dir (project dir) | Lock dir | State dir |
|---|---|---|---|---|
| `branch:<b>` | `<G>`, the code repo's common dir | `<G>/matyan/data/` (the project dir itself) | `<G>/matyan/state/` | `<G>/matyan/state/` |
| `repo:<url>#<p>` | `$MATYAN_HOME/repos/<h>/git/` (bare) | `$MATYAN_HOME/repos/<h>/data/` (project dir `data/<p>`) | `$MATYAN_HOME/repos/<h>/` | `$MATYAN_HOME/repos/<h>/state/<project>/` |
| `dir:<p>` | none | `<manifest dir>/<p>/` | `<manifest dir>/.matyan/state/` | `<manifest dir>/.matyan/state/` |

`<G>` is `git rev-parse --path-format=absolute --git-common-dir`, run in the manifest's directory. `<h>` is the first 12 hex characters of SHA-256 over the URL exactly as written in the manifest, so two spellings of one URL get two clones; that works, but costs space. In repo mode one data dir and one lock dir serve every project of that data repo on this machine.

- **Lock dir:** `write.lock`, `sync.lock`, and their `*.owner` records (section 8); `data.index`, the private git index (section 9.4); `materialized`, the commit whose files are in the data dir; `last_fetch` (section 11).
- **State dir:** `index.sqlite` with its `-wal` and `-shm` files (section 7); `replica.json` (section 4); `link-scan.json`, the last commit each code work tree's `link scan` stopped at, keyed by the work tree's canonical path (cli.md section 6.23; `--rev` and `--dry-run` don't update it); `sessions/<first 12 hex of SHA-256 of the actor ID>.json` for CLI agents with `MATYAN_SESSION`: the session's delivered notices, touched tickets, asks, description bases and model (cli.md section 7), written atomically (one session per process) and deleted after 30 days unused.
- **Per worktree:** `<manifest dir>/.matyan/` holds `.gitignore` containing `*`, `views/` and `views.lock` (section 15).
- **Global** `$MATYAN_HOME`, by default `~/.matyan` (`%USERPROFILE%\.matyan` on Windows): `config.toml`, `trusted.toml` (section 13), `repos/`, `logs/`.

```toml
# $MATYAN_HOME/config.toml
machine = "laptop"
human = "alice"
[sync]
timeout_s = 120      # per network git command
push_retries = 5
[lock]
timeout_s = 30       # write lock wait
```

| Environment variable | Effect |
|---|---|
| `MATYAN_HOME` | The global directory. |
| `MATYAN_MANIFEST` | Path of the manifest to use. No walk-up. |
| `MATYAN_MACHINE`, `MATYAN_HUMAN` | Override `machine` and `human` from `config.toml`. |
| `MATYAN_SESSION`, `MATYAN_MODEL` | MCP actor session and model (section 1). |
| `MATYAN_AGENT` | The agent name for the MCP server and the CLI; if set, the CLI writes as an agent (section 1, cli.md section 2). |
| `MATYAN_GIT` | The git executable. Default: `git` on `PATH`. |
| `MATYAN_LOCK_TIMEOUT` | Write lock wait, in seconds. |
| `MATYAN_NONINTERACTIVE=1` | Run git non-interactively even with a TTY. |
| `MATYAN_LOG` | Log level for stderr: `error`, `warn` (default), `info`, `debug`. |

## 3. Discovery

1. If `MATYAN_MANIFEST` is set, use that file. If it doesn't exist, fail with `E_NO_PROJECT`.
2. Otherwise walk up from the current directory to the filesystem root. The first directory that holds a regular file `.matyan.toml` wins. None: `E_NO_PROJECT`.
3. Parse and check the manifest (format.md section 2). A `matyan` above 1 is refused.
4. Resolve the data location (section 2). In branch mode, `git rev-parse` must succeed in the manifest's directory; otherwise the error says the manifest needs a git repo.
5. Check that the index belongs to this manifest: `meta.project` and `meta.location` (section 7) must equal the manifest's project and location key (section 13). On a mismatch, fail and name both, unless `replica.json` shows that the state dir itself was copied or moved (section 4, step 2) and the project ID matches: then re-bind the index to the new location and warn. The cause is usually two manifests in one repo naming different branches; v1 supports one data branch per repository. `matyan doctor --rebuild` re-binds after a deliberate rename.

**Worktrees (open question 9).** Every worktree of a code repo checks out its own `.matyan.toml`, and `git rev-parse --git-common-dir` gives the same `<G>` in all of them (lab-verified). So every agent, in any worktree, uses the same data dir, the same index and the same locks. Claims and writes are visible across worktrees on the next call. Views are per worktree, under each worktree's `.matyan/views/`. A worktree whose branch predates the manifest finds no manifest; set `MATYAN_MANIFEST` there. Walk-up from inside `<G>/matyan/data` reaches the main worktree's manifest, because `<G>` lies inside the main worktree.

## 4. Replica ID

`replica.json` in the state dir: `{"id":"k3m9x2q7pa","path":"<canonical absolute state dir>","created":"<RFC 3339 UTC>"}`. The ID is 10 random characters from `0123456789abcdefghjkmnpqrstvwxyz` (OS randomness), which matches format.md `^[0-9a-z]{4,32}$`.

1. Reads use `replica.json` if it exists and matches (step 2). It is created or replaced under the write lock, at the first write that needs it. If it is missing or unreadable then, create a new ID.
2. Canonicalize the state dir path: resolve symlinks, use an absolute path, and on Windows drop the `\\?\` prefix. If it differs from `path`, the state dir was copied or moved (a copied repo, a restored backup at another path, a container mount): create a new ID. The old ID's changes remain and from now on count as another replica's.
3. Write the file atomically (temp file, fsync, rename).
4. **Duplicate detection:** if a merge (section 10, step S4) brings an incoming change whose `replica` is this replica's own ID, two state dirs share the ID; this happens when a copy keeps the same path, as with migrating a home directory to a new machine. The engine creates a new ID before the next write and warns. Convergence never depends on replica IDs being unique. A duplicate only weakens conflict detection, because the two writers' `seen` claims overlap.

The index is kept when the ID changes; it holds only data that is derived from the files.

## 5. Write path

A write is one change (1 to 1000 ops) from one request.

1. Check the request on its own, without the lock: value rules (format.md section 7), and the client rules (`statuses`, `human_only`; mcp.md section 3.3).
2. Take `write.lock` (section 8). If the lock isn't free within the timeout, fail with `E_LOCKED`; nothing is written.
3. Refresh (section 6) under the lock. If the project is blocked by invalid data, fail with `E_INVALID_DATA`.
4. **Checks against the current state, and guards.** This is where compare-and-set guards are evaluated: `if_rev` and `if_status` (mcp.md section 3.9), plus the engine's own preconditions (claimed right now by someone else, a new ticket ID already in use, the description `base` taken from the current `head`). It runs after the refresh and before the HLC is generated, so no other process on this machine can write in between. On a mismatch, release the lock and return `E_STALE` with the current values; nothing is written. Guards cannot stop writes on other machines; those become conflicts (format.md section 8.7).
5. Generate the HLC (format.md section 5). `last` is the maximum over the `replicas` table; the clock is read once. If `last.counter` is 2^32 − 1, use `(last.wall + 1, 0)`. Warn if `last.wall` is more than 10 minutes ahead of the clock.
6. Build `seen`: for every other replica that has, in the index, a change with an op on a ticket this change touches, its maximum HLC from the `replicas` table (the bounded vector of format.md section 6).
7. Build the change object, its canonical bytes, its change ID and its path `ops/<YYYY-MM>/<name>`. Check the result with the same validator readers use.
8. **Atomic write:**
   1. Create `ops/<YYYY-MM>/` if it is missing, then fsync `ops/` (Unix).
   2. Create `.<name>.tmp` in that directory with create-new semantics. If it already exists (a stale leftover), remove it and retry once.
   3. Write all bytes, then `sync_all` (on macOS Rust's std uses `F_FULLFSYNC`), then close.
   4. If `<name>` already exists with identical bytes, remove the temp file; that counts as success. Different bytes cannot happen, because the name contains the hash.
   5. Rename the temp file to `<name>`.
   6. fsync the directory (Unix; ignore `EINVAL` and `ENOTSUP`). On Windows there is no directory fsync: the rename is `MoveFileExW`, which SHOULD use `MOVEFILE_WRITE_THROUGH`.
9. Ingest the change into the index in one transaction (section 7), with `committed = 0`.
10. Release the lock.
11. Regenerate the affected views (section 15).
12. Respond. Success is reported only after step 9, when the change is durable and indexed.

## 6. Read path: refresh

A read never takes the write lock unless the directory holds something new.

1. Read `meta.epoch` and `meta.seq`. A new epoch means another process rebuilt the index: drop the in-memory caches and re-check that the open database file is still the file at its path (compare file identity); if not, reopen it.
2. Stat `ops/` and every `ops/<YYYY-MM>/`. List a directory again only if its mtime differs from `dirs.mtime_ns`, or if it is less than 2 seconds older than `dirs.listed_at_ms` (the "racy" rule, as in git's index). A new month directory changes the mtime of `ops/`. Recording a listing in `dirs` is an SQLite write: it happens only when `write.lock` is free on one try; otherwise the directory is simply listed again next time.
3. In each listed directory:
   - names starting with `.` are temp files, removed only under the lock (step 4);
   - names already in `changes.path` are skipped;
   - any other name is a candidate;
   - a known name that is missing from the listing is a *missing* file. (A data dir that is missing entirely is recreated instead; see section 17.)
4. If there are candidates or missing files, take `write.lock`, list those directories again, and handle them:
   - Read and validate each candidate (format.md section 4.3). A valid one is ingested; an invalid one is recorded in `rejected`, and the project is blocked (`E_INVALID_DATA`) until the file is gone or fixed.
   - Stale `.*.tmp` files are deleted. Under the lock no other writer can own them.
   - A missing file blocks the project; `matyan doctor --fix` restores it (section 17).

   Rows in `rejected` are checked again on every refresh, so a transient problem clears by itself.
5. Ingest is one transaction for all new changes:
   - insert rows into `changes` and `ops`;
   - update `replicas`;
   - refold every ticket that a new op names, and the project state if a project op arrived (format.md section 8: tickets are independent);
   - update the FTS table and `conflicts`;
   - bump `seq`, and record the directories' mtimes.
6. Safety net: long-lived processes do a full listing of every month directory at start and at least every 60 seconds.

A file modified in place keeps its directory's mtime, so a refresh doesn't see it. Sync catches it with a stat sweep (step S2), and `matyan doctor` and index rebuilds verify every byte. Until then the index keeps serving the original bytes, which are also the bytes in git.

**Costs**, measured on 2026-12-20 with `cargo bench -p matyan-engine --bench costs` on an Apple M4, macOS 26.6.2, internal SSD (APFS), warm cache. `crates/matyan-engine/benches/costs.rs` describes the generated data: one ticket per 10 changes, four replicas, a year of changes in 13 month directories, one view per ticket. A figure is the median of 201 runs (refresh), 101 (view check), 31 (the other rows) or 5 and 3 (rebuilds), and the middle one of three bench runs: the machine was shared with other work, and single bench runs at 100k changes differed by up to 50% (three times for the write with views).

| Operation | 10k changes | 100k changes |
|---|---|---|
| Refresh, nothing new (a listing of `ops/` and a stat of each month directory, plus a few small queries) | 0.05 ms | 0.04 ms |
| Full listing (safety net); listing the directories is most of it | 8.4 ms | 132 ms |
| Ingesting one change and refolding its ticket: a refresh that finds one new file, which lists its month directory twice | 2.3 ms | 14 ms |
| — of which the index transaction (insert the change, refold its ticket) | 0.9 ms | 2.0 ms |
| Write path (`comment`, views off, writes back to back) | 19 ms | 123 ms |
| — of which the atomic file write (two fsyncs; `F_FULLFSYNC` on macOS) | 7.7 ms | 8.4 ms |
| Reading one ticket (`get`, views off); it loads every ticket's state, and so does the response of a write | 9.0 ms | 96 ms |
| Write path with views (also the ticket's view, `INDEX.md` and `.generated.json`) | 30 ms | 264 ms |
| View hand-edit check (stat only), one view per ticket | 2.5 ms (1k views) | 34 ms (10k views) |
| Full rebuild (open with no index: read, validate, fold) | 0.52 s | 9.9 s |
| — of which reading and validating every file | 0.20 s | 5.8 s |

## 7. The SQLite index

A disposable cache (D16), built with `rusqlite` and bundled SQLite. Pragmas: `journal_mode=WAL`, `synchronous=NORMAL` (a lost tail is simply ingested again), `busy_timeout=5000`. **Every SQLite write happens under `write.lock`**, so there is one writer at a time, and `SQLITE_BUSY` only comes from checkpoints. Each operation reads inside one read transaction, so it sees one consistent snapshot. An HLC column is stored as two integers, wall and counter.

| Table | Columns (key first) | Notes |
|---|---|---|
| `meta` | `key`, `value` | `schema_version`, `project`, `location`, `epoch` (random, new at each rebuild), `seq` (bumped by every ingest), `built_at`, `engine` |
| `changes` | `id`, `path` (unique, relative to the data dir), `hlc`, `replica`, `actor_id`, `actor_kind`, `v`, `seen` (JSON), `bytes` (BLOB: the exact file), `size`, `mtime_ns`, `committed` (0/1), `seq` | Raw changes. Indexed on (`hlc`, `replica`, `id`). `bytes` allows restoring a lost file. |
| `ops` | (`change_id`, `idx`), `t`, `ticket`, `field`, `op` (JSON) | Indexed on `ticket`. |
| `replicas` | `replica`, `max_hlc`, `count` | `last` and `seen` in O(number of replicas). |
| `tickets` | `id`, `exists`, `deleted`, `title`, `status`, `category`, `priority`, `assignee`, `type`, `created_hlc`, `created_by`, `updated_hlc`, `updated_by`, `desc_head`, `holder`, `holder_op`, `holder_since`, `lease_expires_ms`, `state` (canonical JSON of the whole folded ticket), `seq` | Indexed on (`deleted`, `category`, `priority`, `created_hlc`) for `next`. `exists = 0` for ops whose `create` hasn't arrived yet. |
| `ticket_sets` | (`ticket`, `field`, `value`) | labels, deps, links and extra sets. Indexed on (`field`, `value`) for reverse dependencies. |
| `notes` | `op_id`, `ticket`, `hlc`, `actor_id`, `kind`, `body` | Includes the synthetic `rev:` notes. |
| `conflicts` | `id`, `ticket`, `kind`, `field`, `candidates` (JSON), `result_op`, `resolved_by`, `seq` | `seq` is the ingest that first found the conflict; it drives the "new conflicts" output. |
| `config` | `key`, `value` (JSON), `op_id` | |
| `asks` | `op_id`, `replica`, `question`, `options`, `ticket`, `actor_id`, `hlc`, `answer`, `answer_op`, `answer_actor` | `replica` gives the total order of format.md section 6 for the inbox. |
| `search` | FTS5: `ticket` UNINDEXED, `title`, `body` (description, notes, labels) | `tokenize='unicode61 remove_diacritics 2'` |
| `dirs` | `path`, `mtime_ns`, `listed_at_ms` | The refresh fast path. |
| `rejected` | `path`, `reason`, `checked_at_ms` | Invalid files that block the project. |

**`schema_version`** covers both the tables and the fold code; any change to either one bumps it. The current value is 2.

**Rebuild** happens when:
- the file is missing;
- the file is not a database or is corrupt;
- `schema_version` is older than this build's;
- the user runs `matyan doctor --rebuild`.

If the version is **newer**, the process refuses to touch the index, with "index built by a newer Matyan; upgrade or restart this process". Without that rule two versions could keep rebuilding over each other.

The rebuild runs under `write.lock` in one transaction: drop and create all tables, list every file, validate every byte, ingest everything, and store a new `epoch`. If any file is invalid, the project is blocked, and what happens to the index depends on whether a usable one exists:

- **A usable index:** the rebuild is rolled back. The index keeps its rows, and with them `changes.bytes`, from which `doctor --fix` restores pending files (section 17); the invalid files are recorded in `rejected`. This is why `doctor --fix` runs before `--rebuild` (cli.md section 6.20).
- **No usable index** (missing, corrupt, or an older `schema_version`): the index is built from the valid files, and the invalid ones are recorded in `rejected`.

A corrupt file is first deleted together with its `-wal` and `-shm`. On Windows a file that another process holds open can't be deleted; the error then asks the user to close other Matyan processes. Other processes see the new epoch, or a replaced file, at their next refresh (section 6, step 1).

## 8. Locks

| Lock | Location | Held during | Wait |
|---|---|---|---|
| `sync.lock` | lock dir | one whole sync (section 10) | until the running sync ends, at most `[lock] timeout_s` + 2 × `[sync] timeout_s` × (`push_retries` + 1), then `E_LOCKED` |
| `views.lock` | `<manifest dir>/.matyan/` | ingesting hand edits and regenerating views in one worktree | try once; if busy, skip, because another process is doing it |
| `write.lock` | lock dir | the write path steps 3–9; refresh with ingest; the commit and merge steps of sync (S2, S4); rebuilds; repairs | `[lock] timeout_s` (default 30 s), then `E_LOCKED` |

Rules:

- **Order:** `sync.lock` before `views.lock` before `write.lock`. Nothing takes them in another order, so locks can't deadlock.
- **`write.lock` is held only around writes and index ingest.** It is never held during a fetch or a push, never while waiting on the network, and never while a TUI or an MCP server sits idle between operations.
- **It covers:**
  - HLC and `seen` generation, which makes each replica write serially, in HLC order (the prefix property, format.md section 6);
  - every addition to the data dir, whether by the write path or by materialization (section 9.4);
  - every update of `refs/heads/<b>` by Matyan;
  - every SQLite write.
- **It doesn't cover:** index reads (WAL snapshots), the no-news refresh, network git commands, view files (`views.lock`), other machines, and git commands the user runs by hand.
- **A busy lock ends in `E_LOCKED`** after the timeout, with a message that names the holder. It never yields empty or partial results. A read that found new files but can't ingest them fails; it does not answer from an index it knows is behind.
- **Mechanism:** Rust std `File::lock` and `try_lock` (stable since Rust 1.89). That is `flock(LOCK_EX)` on Linux and macOS and `LockFileEx` on Windows. A lock is waited for by polling `try_lock` with a backoff from 10 to 200 ms. The lock file is created when missing and never deleted or written. The OS releases the lock when the descriptor closes or the process dies, `kill -9` and crashes included, so a crashed holder needs no stale-lock logic. The next holder repairs what the crash left (section 16).
- **Holder record:** right after acquiring a lock, the holder writes `<lock>.owner` as `{"pid":4242,"command":"matyan sync","actor":"laptop/alice","since":"2026-12-20T10:00:01.123Z"}`, and truncates it on release. It is a separate file because Windows locks are mandatory: other processes could not read a locked `write.lock`. After 2 seconds of waiting the CLI prints `waiting for the write lock (held by pid 4242, matyan sync, 3 s)` to stderr. The `E_LOCKED` message is `the write lock of project <p> was held for 30 s by pid 4242 (matyan sync since 10:00:01); nothing was changed. Retry; if it persists, check that process.`
- **Platforms:** Locks are advisory on Unix and mandatory on Windows; Matyan behaves the same on both. On network filesystems (NFS, SMB) and across a VM boundary (Docker Desktop bind mounts), file locks are unreliable. State and lock dirs on such filesystems are not supported; Matyan warns when it detects one.

## 9. The git layer

### 9.1 Branch mode without a git worktree (finding F4)

**Decision: Matyan never checks out the data branch.** The data dir is a plain directory that Matyan writes itself. Commits and merges are built with plumbing commands and a private index file. No command touches the user's `HEAD`, the user's index, or any worktree. This replaces D11's hidden `git worktree` (ADR-0011).

**Why.** In the lab (section 18), with the worktree design:
- `cp -R` of a repo left the copy's data worktree pointing at the *original* repo, so git commands in the copy would have committed into the original;
- user hooks (`post-checkout`, `post-commit`) ran on Matyan's operations;
- `core.autocrlf=true` rewrote change files with CRLF on checkout, which makes them invalid;
- a global excludes file hid change files from `git add`;
- a deleted worktree directory made `git worktree add` fail until a prune;
- the branch could not be checked out anywhere else ("already used by worktree").

`--relative-paths` (git 2.48) fixes copies, but it sets `extensions.relativeWorktrees` and `core.repositoryformatversion=1` in the user's repo, which older git, libgit2 and JGit tools refuse. Beads hit the same class of bugs with its hidden `.git/beads-worktrees/`.

With plumbing:
- the copy problem disappears, because there is no `.git` pointer file;
- prune, `worktree lock`, bare repos and "already checked out" no longer apply;
- line endings can't be converted, because Matyan writes the bytes itself;
- materialized files are written atomically, while git writes checkout files in place.

**The cost:** about 150 lines of git plumbing in `matyan-git`, and users browse the data with `git log matyan-data` and `git show matyan-data:ops/...` instead of `cd`. Bare repos work: `<G>` is the bare repo. If the user checks the data branch out anyway, sync refuses to move it (step S0).

### 9.2 How git is run

- **Invocation:** always `git --git-dir=<git dir> <safe config> <subcommand>`, never relying on the current directory. Minimum git version 2.31 (for `--path-format=absolute`), checked once per process with `git --version`; the parser accepts suffixes such as `(Apple Git-155)`. On failure: `git 2.31 or later is required`.
- **Safe config**, passed with `-c` on every command (Windows adds `core.longpaths=true`):
  ```
  core.hooksPath=<lock dir>/no-hooks
  core.autocrlf=false
  core.eol=lf
  core.safecrlf=false
  commit.gpgSign=false
  color.ui=false
  ```
  `no-hooks/` is an empty directory. It disables every hook: `reference-transaction` runs even for plumbing `update-ref`, which the lab showed. Push also gets `--no-verify --no-signed`. Read-only status commands add `--no-optional-locks`.
- **Environment:**
  - Unset every variable that `git rev-parse --local-env-vars` prints (`GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_COMMON_DIR`, `GIT_OBJECT_DIRECTORY` and the others). Then set `GIT_INDEX_FILE` explicitly only where section 9.4 says so.
  - Set `LC_ALL=C`, so stderr can be classified.
  - stdin is the null device.
- **Non-interactive mode** applies when stdin is not a TTY, in the MCP server, in the TUI, or with `MATYAN_NONINTERACTIVE=1`. It sets `GIT_TERMINAL_PROMPT=0` and `GCM_INTERACTIVE=never`. Unless the user has set `GIT_SSH_COMMAND`, `GIT_SSH` or `core.sshCommand`, it also sets `GIT_SSH_COMMAND="ssh -o BatchMode=yes"`, because ssh asks for passphrases on `/dev/tty`, which an MCP server may still have. Credential helpers and ssh-agent keep working. The human CLI with a TTY lets git prompt.
- **Timeouts:** network commands get `[sync] timeout_s` (120 s); local ones get 60 s. In non-interactive mode, on Unix the child runs in its own process group (`process_group(0)`) and gets `SIGTERM`, then `SIGKILL` after 2 s, so ssh and credential helpers die too (signalled with the `kill` utility, `kill -s TERM -- -<pgid>`, since the workspace forbids `unsafe`). In interactive mode the child stays in the terminal's foreground process group so git and ssh can prompt on `/dev/tty` (a background group that reads the terminal is stopped by `SIGTTIN`); a timeout then kills only git, and Ctrl-C reaches the whole tree. On Windows the child is killed. The engine then releases any lock and reports `E_SYNC` (`git <cmd> timed out after 120 s`).
- **Identity:** for each of `user.name` and `user.email` that git config does not set, add `-c user.name=matyan` or `-c user.email=matyan@<machine>.invalid`. `GIT_AUTHOR_*` and `GIT_COMMITTER_*` still win, because git prefers them over config. This avoids both "Please tell me who you are" (with `user.useConfigOnly`) and identities guessed from the host name.
- **Untrusted arguments:** remote names and URLs come after `--` (`git fetch -- <r> <refspec>`, `git clone --bare -- <url> <dir>`), and a remote name or URL starting with `-` is refused, because a manifest is untrusted input (`--upload-pack=...`).
- **Scratch index:** commands with `GIT_INDEX_FILE` also get `-c core.splitIndex=false -c core.fsmonitor=false`, so a user's split index or fsmonitor never writes beside `<G>`.
- **Object format.** The repo may use SHA-1 or SHA-256 (the human's own repo uses SHA-256). Matyan MUST:
  - accept object IDs of 40 or 64 hex characters, and never assume a length;
  - get the empty tree by running `git mktree </dev/null` in that repo, never a hard-coded ID;
  - fetch by ref name only, never by raw object ID: sync wants the remote branch's tip, which only the ref names, and a missing branch must be told apart from other failures (section 10, S3). (An early report said GitHub refuses fetches by SHA-256 object ID; the lab found it serves them, section 18. The rule doesn't depend on it.)

  A repo-mode clone takes the remote's format from `git clone --bare`. Git cannot exchange data between repos of different formats, so Matyan never converts. Change IDs (format.md section 4.3) don't depend on git's format.
- **Remote and branch:** branch mode uses `branch.<b>.remote` if set, else `origin` if it exists, else the only remote, else none (commit only; with several remotes it warns). Repo mode uses `origin` and the branch that the bare clone's `HEAD` names (the remote's default branch).

### 9.3 Paths and the `.gitattributes` file

An **op path** is any path in the data branch with a directory segment equal to `ops`; every other path is a non-op path. `matyan init` writes a `.gitattributes` containing `* -text` at the project directory's root and commits it with the first commit, so a user who checks the branch out with `core.autocrlf=true` keeps the bytes exact. Dir mode writes the same file into the data dir. Matyan doesn't materialize non-op paths.

### 9.4 Plumbing procedures

`B` is `refs/heads/<b>`. `X` is `<lock dir>/data.index`, a scratch index used only through `GIT_INDEX_FILE=X`. All procedures run under `write.lock`.

A ref is looked up **exactly**: `git for-each-ref --format='%(refname) %(objectname)' -- <ref>`, keeping only the line whose name equals `<ref>` (section 11). `git rev-parse -q --verify <ref>` MUST NOT be used: when the ref is missing it falls back to other refs, such as the tag `refs/tags/refs/heads/<b>`, which a fetch of the code repo can bring along.

**P-commit** (commit the pending files):
1. `old` = the exact lookup of `B`; absent in repo mode before the first commit.
2. If `materialized` ≠ `old`, run P-reconcile first.
3. `GIT_INDEX_FILE=X git read-tree <old>`, or `git read-tree --empty` if there is no `old`.
4. `tracked` = `GIT_INDEX_FILE=X git ls-files -z`. The files are every regular file at an op path in the data dir with no path segment starting with `.`. `pending` = files − tracked. This covers every project in a repo-mode data dir.
5. Validate every pending file in full. If one belongs to the project being synced, record it in `rejected` and abort with `E_INVALID_DATA`; as in S2 (section 10), the block lasts until the file is repaired. If one belongs to another project of the same data dir, leave it out and report it.
6. If nothing is pending, stop. Otherwise get the blob IDs from `git hash-object -w --no-filters --stdin-paths` (absolute paths, one per line), in batches of at most 500 paths: each batch is one command with the local timeout (section 9.2), so a large import never needs more than that from one process.
7. `GIT_INDEX_FILE=X git update-index -z --add --index-info`, fed records `100644 SP <blob> TAB <path> NUL`.
8. `tree` = `GIT_INDEX_FILE=X git write-tree`.
9. `commit` = `git commit-tree <tree> [-p <old>] -m "matyan: <n> changes from <machine>"`.
10. `git update-ref -m "matyan: commit" B <commit> <old>`, with the empty string as `<old>` when creating. This is a compare-and-set: if `B` moved, git refuses ("is at X but expected Y"); go back to step 1, at most 3 times.
11. Write `materialized` = `commit`, and set `committed = 1` for these changes in each affected index.

**P-reconcile** (make the data dir hold every op file of `B`):
1. `tip` = the exact lookup of `B`; `m` = the content of `materialized`, or the empty tree if it is absent. If `tip` = `m`, stop.
2. `git diff-tree -r -z --raw --no-renames --no-abbrev <m> <tip>` (plumbing: porcelain `diff` reads user settings such as `diff.relative`), keeping op paths only.
3. Only status `A` with mode `100644` or `100755` is accepted. Any `M`, `D` or `T`, a symlink (`120000`), a gitlink (`160000`) or a path that P-gate step 3 refuses blocks the project (`E_INVALID_DATA`, "data branch changed outside Matyan").
4. Read the blobs with `git cat-file --batch`; it reads one ID per line and answers `<id> blob <size> LF <bytes> LF`. Validate each blob with its path.
5. Write each file as in section 5, step 8. An identical existing file is skipped; a different one blocks the project.
6. fsync the directories, then write `materialized` = `tip`.

**P-gate** (judge incoming commit `R` against ours, `H`; requirement R2, D9):
1. `bases` = `git merge-base --all H R`. If there are none (unrelated histories, such as two machines that each created the branch), use the empty tree.
2. For each base: `git diff-tree -r -z --raw --no-renames --no-abbrev <base> <R>`. One diff per base is used because the three-dot form `H...R` fails with "no merge base" for unrelated histories, and with several bases it silently uses one of them (lab-verified).
3. On op paths only status `A` with mode `100644` or `100755` is allowed. Anything else rejects the whole merge, with the path and the reason (`modified`, `deleted`, `type changed`, `symlink`, `submodule`). An op path is also refused when a segment could leave the data dir or git would not put it in an index (format.md section 10): reason `unsupported` when any segment is empty, `.` or `..`, contains `\`, starts with a drive prefix (`C:`), or names `.git` as git sees it (in any case, with trailing dots, spaces or `:<stream>` as NTFS allows, such as `.git.`, as the short name `git~1`, or with code points that HFS+ ignores); reason `bad_path` when a segment of its project directory starts with `.`. A tree from a remote can hold such names, because fetch does not run fsck.
4. Read every added blob (`cat-file --batch`) and validate it with its path (format.md section 4.3). An unsupported `v` rejects the merge with "remote has format version <v>; upgrade Matyan".
5. Non-op paths are not validated (format.md sections 3 and 10). They are listed in the report (at most 20) and kept by P-merge.
6. A valid addition at a path that `H` already has is identical by construction (the name contains the content hash), so it is harmless.

**P-merge:**
1. If `R` = `H` or `git merge-base --is-ancestor R H`, nothing is incoming.
2. Run P-gate; if it fails, stop.
3. If `git merge-base --is-ancestor H R`, then `new` = `R` (fast-forward). Otherwise build the union:
   1. `GIT_INDEX_FILE=X git read-tree H`.
   2. `update-index -z --add --index-info` with every gated addition.
   3. Non-op changes from the first base to `R` are applied the same way, theirs winning; a deletion is the record `0 <null id> TAB <path>`, where the null ID has the repository's hash length (40 or 64 zeros). Non-op paths are never materialized.
   4. `git write-tree`, then diff `H` and `R` each against the tree, as in P-reconcile step 2. The union MUST keep every op file of both sides unchanged: if either diff has anything but additions on an op path, refuse the merge with `E_REMOTE_INVALID` and change nothing. `update-index` exits 0 while it silently skips a path it refuses (a `.git`-like segment) and replaces a directory with a file of the same name (an incoming non-op file `ops` over our `ops/`), and the gate, which judges `base..R` only, can't see either.
   5. `new` = `git commit-tree <tree> -p H -p R -m "matyan: merge <remote>/<b>"`.

   The lab checked that this union equals `git merge-tree --write-tree H R` (git 2.38 or later, which is therefore not required).
4. `git update-ref B <new> H` (compare-and-set).
5. Run P-reconcile, which materializes the incoming files, then ingest them (section 6).

## 10. Sync

Git modes run steps S0–S6 (D20). A sync is per data dir; in repo mode it covers every project in that data repo. In repo mode, S2 and S4 also update the indexes of the other projects of the data repo that this machine has opened: their newly committed changes get `committed = 1`, and their incoming files are ingested with `committed = 1`.

- **S0.** Take `sync.lock` (section 8). Check the git version. Resolve the remote `r` and the branch `b`.
  - In branch mode, read `git worktree list --porcelain`. If any worktree has `branch refs/heads/<b>`, fail with `E_SYNC`: `the data branch <b> is checked out at <path>; switch that worktree to another branch`. With several remotes and none chosen (section 9.2), add the warning `remote_ambiguous`.
  - Under `write.lock`, delete ref lock files of `B` and `refs/remotes/<r>/<b>` older than 60 s (section 16), each with the warning `stale_ref_lock`.
  - In repo mode, if neither `B` nor `refs/remotes/origin/<b>` exists, ask the remote for its default branch (`git ls-remote --symref origin HEAD`). If it names another branch, point the clone's `HEAD` at it (`git symbolic-ref HEAD refs/heads/<default>`) before fetching, use it as `b`, and add the warning `default_branch` (section 12).
- **S1.** Ingest hand-edited views (section 15).
- **S2.** Under `write.lock`:
  1. Do a stat sweep: compare every committed file's size and mtime with `changes.size` and `changes.mtime_ns`. For a file that differs, compare its bytes with `changes.bytes`. Equal bytes only update `mtime_ns`. Other bytes fail the sync with `E_INVALID_DATA` (reason `modified`) before anything is committed (R2), and `doctor --fix` rewrites the file from git. The file is recorded in `rejected`, so the block is stored in the index: every later command, in every process, fails with `E_INVALID_DATA` until the file is repaired (section 6, step 4).
  2. Refresh, then run P-commit (which runs P-reconcile first if needed).
  3. Release the lock.
- **S3.** Fetch, with no lock held. With no remote, go to S6 (`committed <n> changes; no remote configured`).
  1. Record `R_old` = the exact lookup of `refs/remotes/<r>/<b>` (section 9.4).
  2. Run `git fetch --quiet --no-tags --no-recurse-submodules --no-write-fetch-head <r> +refs/heads/<b>:refs/remotes/<r>/<b>`.
     - **On failure:** run `git ls-remote --exit-code --heads <r> refs/heads/<b>`. Exit 2 means the remote has no branch yet; go to S5 with `H2` = tip and no `R`, and the push creates the branch. Otherwise classify git's stderr: `could not read Username`, `terminal prompts disabled`, `Authentication failed`, `Permission denied` or `Host key verification failed` mean `auth`; `Could not resolve host`, `Failed to connect`, `Connection refused`, `timed out` or `Network is unreachable` mean `offline`; anything else is `error`. Then record `attempt_at` and `error` in `last_fetch` (section 11), report and stop with `E_SYNC`. The local commit is kept.
     - **On success:** write `last_fetch`, and set `R` = the tracking ref. If `R_old` exists and `git merge-base --is-ancestor R_old R` fails, the remote was rewritten: add the warning `remote_rewritten` and continue. The union merge puts back whatever the rewrite dropped.
- **S4.** Under `write.lock`, run P-merge. If the gate fails, report the rejected files, record them as `refused` in `last_fetch` (section 11), and stop with `E_REMOTE_INVALID` and the `sync_refused` notice; there is no push. Otherwise clear `refused`, ingest the incoming files, and record new conflicts (`conflicts.seq` above the sync's starting `seq`) and claim changes (section 14). Run the duplicate-replica check (section 4). Set `H2` = tip, then release the lock.
- **S5.** Push, with no lock held, unless `H2` = `R`: `git push --porcelain --no-verify --no-signed <r> <H2>:refs/heads/<b>`. The full ref name is needed; with a bare object ID as the source, git refuses a short destination. Parse the stdout line for `refs/heads/<b>`:
  - **Flag ` ` (fast-forward), `*` (new) or `=` (up to date):** success. Run `git update-ref refs/remotes/<r>/<b> <H2>` yourself, because with a narrow fetch refspec, as in single-branch clones, push doesn't update the tracking ref (lab-verified).
  - **`!` with `[rejected] (fetch first)` or `(non-fast-forward)`:** another machine pushed first. Wait 200 ms × attempt, plus up to 200 ms of random jitter, and go back to S3, at most `push_retries` (5) times. After that: `E_SYNC` (`the remote kept changing; try again`).
  - **`!` with `[remote rejected] (<reason>)`** (a server hook or a protected branch): `E_SYNC` with the reason, and no retry.
  - **No such line and a non-zero exit:** classify as in S3.
- **S6.** Regenerate the views, release `sync.lock`, and return the report.

Changes written while the sync runs remain pending for the next sync. `sync` with `push: false` stops after S4.

**Dir mode:** S1 and a refresh only; the report has `mode` `dir` and `status` `ok`, and the CLI prints `sync: not available for dir: data`.

**Sync report** (the engine's result; mcp.md section 5.12 and cli.md render it):

| Field | Content |
|---|---|
| `status` | `ok`, `committed_only` (no remote), `offline`, `auth`, `rejected` (gate), `push_failed`, `push_refused`, `error` |
| `mode` | `branch`, `repo` or `dir`. |
| `committed`, `received`, `pushed` | Change counts; in repo mode `committed` and `received` count every project of the data dir. `pushed` = op-path additions in `git diff-tree -r -z --no-renames --diff-filter=A <R> <H2>`. |
| `commit` | The commit P-commit made, or `null`. |
| `head` | The tip of `B` after the sync. |
| `push` | `created`, `fast_forward` or `up_to_date`; `null` when nothing was pushed (no remote, `push: false`, already up to date, or a failure). |
| `push_requested` | Whether the push step was asked for (`false` with `push: false`). |
| `received_tickets` | Tickets of this project touched by received changes. |
| `new_conflicts` | Conflicts first found during this sync, unresolved ones only. |
| `claims_lost` | `[{ticket, actor, winner}]`: active claims of this machine's actors on tickets touched by received changes, whose holder is now someone else (`winner`) or no one (`null`) (section 14). |
| `rejected` | `[{path, reason, detail}]` from the gate. |
| `warnings` | `[{kind, message, paths}]`, kinds below. |
| `attempts`, `remote`, `branch`, `last_fetch`, `git_stderr` | `attempts` counts fetches (1 plus the push retries). `last_fetch` is the last successful fetch. `git_stderr` is the last 5 lines on failure. |

Warning kinds:

| Kind | When |
|---|---|
| `remote_rewritten` | `R_old` is not an ancestor of `R` (S3). |
| `clock_skew` | Received changes dated more than 10 minutes ahead of this machine's clock; `paths` names them. |
| `ignored_paths` | Non-op paths came in (P-gate step 5); `paths` lists at most 20, leaving out `.gitattributes`. |
| `duplicate_replica` | A received change carries this replica's ID (section 4). |
| `pending_during_sync` | Changes written while the sync ran stay pending; the message starts with `pending_during_sync <n>`. |
| `remote_ambiguous` | Branch mode with several remotes and none chosen (section 9.2); nothing is fetched or pushed. |
| `skipped_invalid` | Invalid pending files of other projects of the data dir were not committed (P-commit step 5); `paths` names them. |
| `default_branch` | Repo mode switched to the remote's default branch (S0). |
| `stale_ref_lock` | A stale ref lock was deleted (S0). |
| `tracking_ref` | The push succeeded, but `refs/remotes/<r>/<b>` could not be updated; the next fetch fixes it. |

## 11. Status

Every value is cheap and can be read without a lock.

| Value | How |
|---|---|
| `pending` | `SELECT count(*) FROM changes WHERE committed = 0`. P-commit corrects the flags at every sync. |
| `unpushed` | Op-path additions in `git --no-optional-locks diff-tree -r -z --no-renames --diff-filter=A <T> <tip>`. With no `T`, every committed change is unpushed. |
| `incoming` (as of the last fetch) | The same diff in the other direction, `<tip> <T>`. |
| `ahead` / `behind` | `git rev-list --left-right --count <tip>...<T>` |
| `last_fetch` | The `last_fetch` file in the lock dir (below). |

The `last_fetch` file is `{"ok_at":..., "attempt_at":..., "error":null|{"kind","message"}, "refused": absent|{"commit","remote","branch","at","files":[{"path","reason","detail"}]}}`. `ok_at` is the last successful fetch and `attempt_at` the last attempt, both RFC 3339 UTC. `error` is the last attempt's failure: `kind` is `offline`, `auth` or `error` (section 10, S3), and `message` is the last line of git's error. `refused` is set when the gate refuses incoming data (S4) and cleared by the next successful merge; it drives the `sync_refused` notice (mcp.md section 4.5) and doctor's `incoming` check (cli.md section 6.20).

`T` is `refs/remotes/<r>/<b>`. Both refs come from one `git for-each-ref --format='%(refname) %(objectname)' B <T>`, which doesn't fail when one is missing. Results are cached per (`tip`, `T`) pair. A tree diff touches only the subtrees that changed: about 30 ms for one addition in a 100k-entry tree (lab).

## 12. First connection

**`matyan init`, branch mode** (`--data branch:<b>`, default `matyan-data`):
1. `top` = `git rev-parse --show-toplevel`; the manifest goes there unless `--dir` says otherwise. Refuse if `.matyan.toml` exists.
2. Resolve `<G>`. Create `<G>/matyan/state/` and `no-hooks/`, then take `write.lock`.
3. If `B` exists, use it. If `refs/remotes/<r>/<b>` exists, run `git update-ref B <that id> ""`. Otherwise create the root commit:
   1. `ga=$(printf '* -text\n' | git hash-object -w --no-filters --stdin)`
   2. `tree=$(printf '100644 blob %s\t.gitattributes\n' "$ga" | git mktree)`
   3. `c=$(git commit-tree "$tree" -m "matyan: init project <project>")`
   4. `git update-ref -m "matyan: init" B "$c" ""` (create-only: it fails if `B` already exists)
4. Create `<G>/matyan/data/`, then run P-reconcile, write `replica.json`, and build the index.
5. Write `.matyan.toml` (temp file and rename) and `.matyan/.gitignore`, then record trust (section 13).
6. Print the next steps: commit `.matyan.toml` on the code branch (Matyan never touches code branches or the user's index), and run `matyan sync` to publish the data branch.

**Opening a fresh clone** whose manifest says `branch:` follows steps 2–4 under `write.lock` (if a second process arrives at the same time, it waits and then finds the work done). The branch comes from `B` if it exists, else from `refs/remotes/<r>/<b>`, else a new root commit. In the last case the CLI prints `no data branch found locally; created an empty one. Run matyan sync to fetch the remote's data.` A normal clone has `origin/<b>`. A single-branch or shallow clone doesn't, and gets the empty root; its first sync merges the unrelated histories, which the gate allows. The project starts untrusted (section 13).

**Repo mode** (`--data repo:<url>#<p>`). A `<p>` with an `ops` segment is refused with `E_ARG` (format.md section 2), at init and at every open, before step 1.
1. Create `$MATYAN_HOME/repos/<h>/` and take its `write.lock`.
2. If `git/` is missing, run `git clone --bare --quiet <url> git.tmp-<random>`, then rename it to `git`. The clone takes the remote's object format and default branch (for an empty remote, the local `init.defaultBranch`). Add the tracking refspec by running the S3 fetch once. A failed clone (or that first fetch) is `E_SYNC` with git's message.
3. If `B` doesn't contain `<p>/`, commit `<p>/.gitattributes`. Get its blob from `hash-object -w --no-filters --stdin`, then run P-commit's steps 3 and 7–10 (with no `B` yet, `read-tree --empty` and no `-p`).
4. Run P-reconcile into `data/`, create `state/<project>/`, then write the manifest, `.gitignore` and the trust entry.

Opening a repo-mode manifest on a new machine runs steps 1–2 and 4, without the manifest. The first open needs the network. If the remote was empty at clone time, the clone's `HEAD` names a guess (`init.defaultBranch`): when neither `B` nor `refs/remotes/origin/<b>` exists at S0, sync asks the remote for its default branch and points `HEAD` at it before fetching (section 10, S0). If `B` doesn't exist when P-commit creates it, the commit also adds `<p>/.gitattributes`. If `B` does not exist when an incoming `R` arrives (the remote was empty at clone time and another machine pushed first), S4 runs the P-gate with `H` = the empty tree, then `git update-ref B <R> ""`, then P-reconcile.

**Dir mode:** create `<p>/ops/`, write `<p>/.gitattributes`, create the state dir, write the manifest and `.gitignore`, and record trust.

## 13. Trust (D17)

- **Key:** the data location, not the manifest path, so that every worktree of a repo shares one decision. The keys are `branch:<G>#<b>`, `repo:<url>#<p>` and `dir:<canonical data dir>`. `$MATYAN_HOME/trusted.toml` holds `[[project]]` entries with `location`, `project`, `manifest` (the path where trust was given, for display), `at` and `how` (`init` or `trust`).
- **When to ask:** the first time a client opens a location that isn't listed. `matyan init` adds its entry itself. A fresh clone, a copied or moved repo, and a new data repo all start untrusted.
- **CLI with a TTY:** show the manifest, the remote URL (`git remote get-url <r>`), the data location, the ticket count and the first 20 lines of `config.context`, then ask `Trust this project? [y/N]`. Reading local data to show this is safe for a human. `matyan trust [--yes]` does the same explicitly, and `matyan trust --revoke` removes the entry. An agent can't grant trust: `matyan trust` run as an agent fails with `E_HUMAN_ONLY`, `--yes` included (cli.md section 6.2).
- **CLI without a TTY, and the MCP server:** read tools work. Writes, sync and view ingestion fail with `E_UNTRUSTED`. `config.context` is withheld (mcp.md section 3.2). The `untrusted` notice tells the agent to ask the human to run `matyan trust` in `<manifest dir>`.

## 14. Claims across machines

- **Locally,** claims are exact: write-path step 4 checks "claimed right now by someone else" under the lock. Two agents on one machine can never both win.
- **Across machines,** a claim is only local until it is pushed. The fold settles concurrent claims as "earliest HLC wins" (format.md section 8.6), so a claim that won locally can lose once a sync brings an earlier one. While the claim hasn't been pushed and the project has a remote, the `claim` result says that the claim is local until the next sync.
- **Sync before claim** (`config.sync_before_claim = true`): a full sync runs before the claim and again after it (mcp.md section 3.5). If either sync fails, the claim still goes ahead locally with the `sync_failed` notice, so offline work isn't blocked. This shrinks the double-claim window to the time between one machine's push and the other's fetch.
- **Claim-loss notices:** after every ingest of incoming or other-process changes, the engine compares, for each ticket that this session claimed during its lifetime (kept in memory), the holder before and after. The tickets are found through `tickets.seq` > the session's last seen `seq`. If the holder is no longer this actor, the engine queues `claim_lost`, which names the winner and why (an earlier claim, a takeover or a forced release). If the lease ran out with no successor, it queues `lease_expired`. Agents are told to stop work on the ticket; their notes and changes are kept (mcp.md section 4.5).
- **For the CLI,** the sync report's `claims_lost` lists the overturned claims of every actor on this machine: each claim that was active when the sync started, on a ticket that received changes touched, and whose holder changed (section 10).
- **Leases** are judged in HLC time by the fold, while "right now" uses the local clock. A machine whose clock is behind sees leases last longer; section 17 covers skew.

## 15. View hand-edit ingestion

- **When:** at step 2 of every CLI command, every MCP tool call and every TUI tick, and at sync step S1. There is no watcher in v1, so an edit made while no Matyan process runs is picked up by the next command.
- **How:**
  1. Take `views.lock`; if it is busy, skip this round.
  2. Stat every view and compare size and mtime with `.generated.json`. Hash only the files that differ.
  3. A view whose hash differs from the recorded one and whose mtime is at least 1 second old is a hand edit. A younger file waits for the next operation, so a half-saved editor write isn't read.
  4. Each edit becomes one write (section 5) by the ingesting process's actor, with `"via": "view"` (mcp.md section 3.8).
  5. A view that fails to parse is reported (`view mt-7f3k9.md could not be parsed: <reason>; fix it or delete it to regenerate`) and not ingested.
- **Regeneration:** after an operation whose `seq` moved, regenerate the views of tickets with `tickets.seq` above the last recorded `seq`, plus `INDEX.md`. A new `epoch` regenerates everything. A view whose current hash is not the recorded one is never overwritten, because it holds an edit that hasn't been ingested yet.
- **Atomicity:** views and `.generated.json` are written via temp file and rename. Before replacing a view, the record keeps both the new hash and the previous one. A view that matches either one is not a hand edit, so a crash between the two renames can't fake an edit.
- **Untrusted projects:** edits wait until the project is trusted (mcp.md section 3.2).

## 16. Crash safety

| Crash point | What remains | Recovery |
|---|---|---|
| Write path before the rename | `.<name>.tmp`, possibly partial | Readers ignore dotfiles. The next refresh or write that lists the directory under the lock deletes it, as does `doctor`. The caller never got a success, so it may retry. |
| After the rename, before the directory fsync | The file may vanish after a power loss | Same as never written; no success was reported. |
| After the fsync, before or during ingest | The file is durable, not yet indexed | The next refresh ingests it. A client that retries may write the op twice; LWW ops converge, notes may repeat. |
| P-commit before `update-ref` | Loose objects, a stale `data.index` | Nothing references them; `git gc` prunes them. `data.index` is rebuilt by `read-tree` each time. |
| P-commit after `update-ref`, before `materialized` and the flags | `materialized` is behind the tip | Next S2: P-reconcile finds nothing to write and updates `materialized`; P-commit corrects the flags. |
| A git child killed mid-command | `data.index.lock` in the lock dir; possibly a ref lock (`refs/heads/<b>.lock`, `refs/remotes/<r>/<b>.lock`) | Only Matyan uses `data.index`, so its `.lock` is deleted under `write.lock` before each P-procedure. A ref `.lock` file older than 60 s is deleted under `sync.lock` and `write.lock` at the next sync's S0 (git never holds one that long). git cleans its own temp packs. |
| P-merge before `update-ref` | Objects only | Repeated at the next sync. |
| P-merge after `update-ref`, during materialization | The data dir lacks some incoming files; no file is partial, because each write is atomic | `materialized` ≠ tip, so P-reconcile finishes the job at the next sync or open. |
| During the push | The remote is either updated or not (atomic per ref) | The next sync's fetch tells which. |
| `index.sqlite` mid-transaction | SQLite rolls back | Automatic. |
| Any crash | Locks held | Released by the OS. |

Git can't leave a half-done merge or a `MERGE_HEAD` behind, because Matyan never runs `git merge` and never uses a worktree index. Matyan never takes the user's `<G>/index.lock`, so it never removes it either.

## 17. Failure modes

| Failure | How it is detected | Effect | Recovery |
|---|---|---|---|
| Crash at a sync step | Section 16 | That sync is incomplete. | The next sync finishes it. |
| Push rejected again and again | `!` `[rejected]` five times | `E_SYNC`; the local merge and commit stay. | Sync again later. |
| Network down | fetch or push stderr is `offline` | `E_SYNC`; the local commit stays. Status shows `last_fetch`, and `sync_stale` after 24 h. | Automatic at the next sync. |
| Auth prompt | Non-interactive mode makes git fail fast (`terminal prompts disabled`, ssh `BatchMode`) | `E_SYNC` with reason `auth`. | Run `matyan sync` in a terminal, or set up a credential helper or ssh-agent. |
| Remote force-pushed or rewritten | `R_old` is not an ancestor of `R` | Warning. The union merge keeps every file the rewrite dropped and pushes them back. A rewrite that commits deletions is rejected by the gate. | Restore the deleted files on the remote with a normal commit (`git revert`). Matyan never force-pushes. |
| Invalid op file, local | Refresh validation, the S2 sweep, a rebuild | Project blocked: `E_INVALID_DATA` everywhere. | `matyan doctor` lists the files. `--fix` rewrites committed files from git and pending files from `changes.bytes`. A file that is neither is moved to `<state dir>/quarantine/` only by an explicit `doctor --quarantine`. |
| CRLF-converted file (dir mode in a checkout with `core.autocrlf`, or a file copied from one) | The bytes contain CR LF, and the file is valid once each CR LF becomes LF | Blocked as above, reason `crlf_converted`: `line endings were converted by git; set core.autocrlf=false for this repo or keep the .gitattributes (* -text)`. | `doctor --fix` rewrites the file. |
| Invalid op file, incoming | P-gate | `E_REMOTE_INVALID`; nothing merged; local data intact. Pushes stay rejected until the remote is fixed. | On the remote, delete the bad file with a normal commit. The gate judges the net diff, so the file then never arrives (lab-verified). |
| Unknown format version | `v` > 1 locally (refresh), incoming (gate), or a manifest `matyan` > 1 | Fail closed with "upgrade Matyan". | Upgrade. |
| Disk full | `ENOSPC` while writing the temp file; `SQLITE_FULL`; git errors | No change; the temp file is removed; the error names the disk. If the change file was renamed but ingest failed, the write succeeded and the change is ingested later. | Free space. |
| Two processes syncing at once | `sync.lock` | The second waits, then runs its own sync; after the bound of section 8 it fails with `E_LOCKED`. | None needed. |
| The user's `git fetch` runs at the same time | `cannot lock ref` from the S3 fetch | Treated as transient: one retry after 1 s. | None needed. |
| Data dir deleted | The data dir is missing at open | Recreated. `materialized` is reset and P-reconcile restores every committed file; pending files are rewritten from `changes.bytes` (reported). If the index is gone too, pending changes are lost. | Automatic. |
| Data branch changed by hand (checked out, committed or reset) | S0 worktree check; P-reconcile sees `M`/`D`, or a CAS failure | Sync refused, or the project blocked. | Switch away from the branch; restore the branch tip; `doctor`. |
| Files in the data dir edited by hand | New files at refresh, changed bytes at the S2 sweep or P-commit, missing files at refresh | A valid new file is accepted as a change; anything else blocks the project. A file changed in place stays blocked in the index (`rejected`), for every later command and process. | `doctor --fix`. |
| Clock skew | A change's `wall` > now + 10 min (warning `clock_skew`) | HLCs follow the furthest clock, so causality holds. Leases look longer on a machine that is behind and shorter on one that is ahead. | Fix NTP; no data repair needed. |
| State dir copied with the repo | `replica.json` path mismatch; duplicate replica at merge | New replica ID; the copied index stays valid (paths are relative); trust is asked again. | Automatic. |
| Index corrupt or from a newer version | Open error, or `schema_version` | Rebuild, or a refusal (section 7). | Automatic, or upgrade. |
| git missing or older than 2.31 | `git --version` | Branch and repo modes are unavailable. | Install git. |

## 18. Lab verification

Everything below was run in throwaway repos under the scratchpad with **git 2.50.1 (Apple Git-155)** on macOS, against local bare remotes. It ran with an isolated `GIT_CONFIG_GLOBAL`, user hooks installed and a hostile `core.autocrlf=true`, and the plumbing flow ran in both a **SHA-1 and a SHA-256** repo.

- **Plumbing (section 9.4):**
  - the root commit (`hash-object -w --no-filters --stdin`, `mktree`, `commit-tree`, `update-ref B <c> ""`, which refuses a second create);
  - P-commit with `GIT_INDEX_FILE` (`read-tree`, `hash-object --stdin-paths`, `update-index -z --add --index-info`, `write-tree`, a CAS `update-ref` and its "expected" error);
  - the union merge, equal to `git merge-tree --write-tree`;
  - materialization with `cat-file --batch`;
  - the user's `HEAD`, the `HEAD` of a linked worktree and the staged index all byte-identical afterwards;
  - no hooks ran, including `reference-transaction`, which does run without the `core.hooksPath` override;
  - `--git-dir` on a bare repo.
- **Object formats:** in SHA-1 and SHA-256, the empty tree from `mktree </dev/null` and `hash-object -t tree /dev/null`, 64-hex IDs in `--raw` output, and `clone --bare` detecting the format, also for an empty remote.
- **Git output and errors:**
  - `--path-format=absolute --git-common-dir` is equal from the main worktree, a linked worktree and inside `<G>` (without the flag it prints `.git`);
  - `git rev-parse --local-env-vars`;
  - fetch with an explicit refspec into a single-branch clone;
  - a fetch of a missing remote branch exits 128 (`couldn't find remote ref`), and `ls-remote --exit-code` exits 2, or 128 when the remote can't be reached;
  - with `GIT_TERMINAL_PROMPT=0` against an HTTP server that answers 401: `could not read Username ...: terminal prompts disabled`, exit 128;
  - `Failed to connect` for a closed port;
  - push `--porcelain` lines for `*` (new), ` ` (fast-forward), `! [rejected] (fetch first)`, `! [rejected] (non-fast-forward)` and `! [remote rejected] (pre-receive hook declined)`;
  - `<id>:matyan-data` refused without `refs/heads/`;
  - push not updating a narrow-refspec tracking ref.
- **The gate:**
  - `--raw` showing `M`, `D`, a symlink `A 120000` and a non-op `README.md`;
  - a bad file later deleted on the remote leaves a clean net diff;
  - a criss-cross with two merge bases (three-dot `diff` warns and picks one);
  - unrelated histories (three-dot fails with `no merge base`; `merge` needs `--allow-unrelated-histories`);
  - a force-push detected by `merge-base --is-ancestor`, whose per-base diff showed only the new file, so the union merge keeps the files the rewrite dropped.
- **Also checked:**
  - `read-tree --empty`;
  - `for-each-ref` exiting 0 with missing refs;
  - `ls-remote --symref <r> HEAD`, which prints nothing for an empty remote;
  - the `branch refs/heads/<b>` lines of `worktree list --porcelain`;
  - `fetch --no-write-fetch-head`.
- **Timings,** for a 100k-entry tree: `read-tree`, a one-file `update-index`, `write-tree` and `commit-tree` together take 167 ms; `ls-tree -r` takes 231 ms; a one-addition `diff-tree` takes 31 ms.
- **Why there is no worktree (section 9.1):**
  - hooks running on `worktree add`;
  - CRLF written on a `core.autocrlf=true` checkout without `* -text`, and LF kept with it;
  - global excludes hiding `*.json` from `git add` without `-f`;
  - a `cp -R` copy whose data worktree resolved to the original repo, fixed only by `git worktree repair`;
  - `--relative-paths` setting `extensions.relativeworktrees` and `repositoryformatversion=1`;
  - a deleted worktree directory blocking `worktree add` until `prune`;
  - "already used by worktree".
- **ssh `BatchMode` (section 9.2),** checked on 2026-12-20 with OpenSSH 10.3p1 on macOS 26.6, against a user-level `sshd` on 127.0.0.1 and against github.com. Each case ran under a pseudo-terminal (`script`), so ssh could prompt, with an 8-second kill timer:
  - unknown host key: without `BatchMode`, ssh waits at "Are you sure you want to continue connecting" until killed; with `BatchMode=yes` it exits 255 in 0.6 s (`Host key verification failed.`);
  - a passphrase-protected key the server accepts, with no agent: without `BatchMode`, ssh waits at "Enter passphrase for key" until killed; with it, ssh exits 255 at once (`Permission denied (publickey).`);
  - the same key loaded in `ssh-agent`: with `BatchMode=yes` the connection succeeds, so agents keep working;
  - `matyan sync` in non-interactive mode over `ssh://` to a SHA-256 bare repo: with the agent key it commits and pushes; without it, it fails in 0.4 s with `E_SYNC` (reason `auth`), git's stderr and the hint, keeps the local commit (`ahead 1`) and exits 7. A key GitHub doesn't know is refused before any passphrase prompt, which is why the passphrase case needs a server that accepts the key.
- **Fetch by SHA-256 object ID from GitHub,** checked on 2026-12-20 against this project's SHA-256 repo on github.com, each into a fresh empty SHA-256 bare repo: a fetch by the full 64-hex ID of the branch tip and of an older commit succeeds over protocol v2 and v0; an unknown ID fails with exit 128 (`upload-pack: not our ref`). A SHA-1 repo fetching from the SHA-256 remote fails with `fatal: mismatched algorithms: client sha1; server sha256`, so Matyan must never convert (section 9.2).
- **Locks, atomic replace and long paths on Linux, macOS and Windows** (2026-12-20): CI runs `crates/matyan-store/tests/platform.rs` and `crates/matyan-cli/tests/platform.rs` on all three, against real processes:
  - each of `write.lock`, `sync.lock` and `views.lock` excludes other processes, is free again after its holder is killed (SIGKILL or `TerminateProcess`), is waited for within its bound, and ends in `E_LOCKED` naming the holder;
  - every temp-and-rename site replaces a file that other handles hold open; on Windows a reader without delete sharing makes the replace fail cleanly (old bytes kept, no temp file), and a view then only warns;
  - concurrent writers of one change file under `write.lock` write it once;
  - full flows, sync included, with paths over 260 characters inside a project and a `MATYAN_HOME`.
- **Known limits on Windows:** a project directory itself longer than 260 characters is not supported (Windows refuses such working directories for processes that aren't long-path aware; the test is ignored there). `std::fs::rename` doesn't pass `MOVEFILE_WRITE_THROUGH`, so section 5's SHOULD for write-through renames isn't met on Windows.
- **Timings:** section 6 holds measured numbers from `cargo bench -p matyan-engine --bench costs`.
