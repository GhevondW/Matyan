# Implementation plan

> **Status: accepted (Gate 3 passed on 2026-12-20; written in the fast track).** The tasks are `tasks/T-0014` to `tasks/T-0076`. The design is in `docs/spec/` and `docs/adr/`; the coordinator's decisions are cited as D1 to D21.

## Status (2026-12-20)

- **Every milestone is implemented** and merged on `main`, M0 to M6: T-0014 to T-0069 and T-0072 to T-0075 are done ([tasks/BOARD.md](../tasks/BOARD.md)). Each milestone has its checkpoint demo, `demo/m0.sh` to `demo/m6.sh` ([demo/README.md](../demo/README.md)). Accepting a milestone is the human's decision.
- **What remains:** dogfooding, [T-0070](../tasks/T-0070-matyan-tracks-itself.md): Matyan tracks its own tasks on `matyan-data` in this repository, followed by the M5 checkpoint, [T-0071](../tasks/T-0071-m5-checkpoint.md); and polish, [T-0076](../tasks/T-0076-integration-polish.md): the gaps where the CLI, MCP and the TUI meet the engine.
- **Where the build differs from this plan:** the TUI is its own crate, `matyan-tui`, not `cli/src/ui/`; several file names in the wave table changed (for example most CLI commands live in `crates/matyan-cli/src/cmds.rs`, not `cmd/*.rs`); and `scripts/check.sh` was never added: CI (`.github/workflows/ci.yml`) and `demo/m0.sh` run the same checks (fmt, clippy with `-D warnings`, every test, the reference vectors). The sections below are the plan as written.

## How to use this plan

- **Order.** A task may start when every task in its `depends_on` is `done`. The first tasks of a milestone depend on the previous milestone's checkpoint task, so the human's approval at each checkpoint gates the next milestone (brief, Phase 4). `depends_on` otherwise lists technical dependencies only.
- **Waves.** The wave table groups tasks whose dependencies are met at the same point. Tasks in one wave own disjoint files and can run as parallel agents. A task may start as soon as its own dependencies are done, without waiting for the rest of the previous wave.
- **One agent, one worktree.** Each agent works on its own branch in its own git worktree, so one agent's unfinished code never breaks another's build. The coordinator merges finished tasks one at a time and runs `scripts/check.sh` after each merge. Disjoint ownership keeps these merges free of conflicts.
- **Ownership.** A task edits only the files in its "Owns" list (repeated in the task's Notes). "edit" marks a file created by an earlier task that this task changes after that task is done.
- **Shared files belong to T-0015.** Every `Cargo.toml`, `Cargo.lock`, `lib.rs`, `main.rs`, `mod.rs` and `error.rs`, and `crates/matyan-cli/src/cli.rs`, are written complete in M0, with every dependency through M6. A task that needs another dependency, module or error code stops and says so in its Handoff; the coordinator adds it between waves.
- **Tests.** Each task owns its test files. A test helper shared by later tasks lives in `tests/common/`; a later task includes a helper file it owns with `#[path = "common/<name>.rs"] mod <name>;` from its own test file instead of editing `tests/common/mod.rs`. Tests that run the `matyan` binary live in `crates/matyan-cli/tests/`, the only package that gets `CARGO_BIN_EXE_matyan`; MCP tests in `crates/matyan-mcp/tests/` run the server in process.
- **Spec.** Implementation tasks don't edit `docs/spec/`. A needed spec change goes into the task's Handoff; the milestone's checkpoint task collects them for the human, because spec changes need approval.
- **Done** means every acceptance criterion is checked and `scripts/check.sh` (fmt, clippy with `-D warnings`, every test, the reference vectors) exits 0. Commits carry a `Ticket: T-NNNN` trailer.

## Crates (D19)

```text
matyan-cli  (binary `matyan`: the CLI, `matyan ui`, `matyan mcp`)
 ├── matyan-mcp ──┐
 └────────────────┴── matyan-engine ──┬── matyan-store ──┐
                                      ├── matyan-index ──┴── matyan-core   (pure: no IO)
                                      └── matyan-git                       (git CLI only)
```

## Milestones

Each milestone ends with a checkpoint task: every test passes on the three OSes in CI, `demo/mN.sh` runs end to end, the docs are updated, a summary goes to the human, and work stops until the human approves.

| Milestone | Goal | Demo | Tasks |
|---|---|---|---|
| **M0 Workspace and CI** | The human installs the Rust toolchain (T-0014). The workspace of D19 with every crate, module stub and dependency; CI on Linux, macOS and Windows running fmt, clippy, tests and the reference vectors. | `demo/m0.sh`: release build, `matyan --version`, `matyan --help`, reference vectors. | T-0014 to T-0017 |
| **M1 Core** | `docs/spec/format.md` implemented and proven: canonical JSON, HLC, validation, the whole fold with conflicts, golden vectors, convergence property tests. The store, the SQLite index, the engine, views, and the CLI on one machine with `dir:` and `branch:` data, no network. | `demo/m1.sh`: a `branch:` project in a temp code repo: create, edit, comment, link, search, hand-edit a view; the code repo's `git status` stays clean. | T-0018 to T-0044 |
| **M2 MCP** | `matyan mcp` with the 12 tools of D21, notices and agent identity; response sizes held to their budgets; many agents on one machine through the write lock and the shared index (D3, no daemon). | `demo/m2.sh`: two scripted agent sessions: one claims, the other is refused; handoff and resume; the token table. | T-0045 to T-0052 |
| **M3 Sync** | `matyan sync` for `branch:` and `repo:` (D20) with the validity gate (D9), push retry, `status`, `doctor`, sync before claim; tests with local bare repos as machines. | `demo/m3.sh`: two machines and a bare remote: changes flow both ways, the same conflict appears on both, a tampered remote file is refused and `doctor` explains it. | T-0053 to T-0060 |
| **M4 Agent workflow** | `next` with dependencies, claim leases and claim-loss notices, handoff and resume, the inbox with `ask_human` and `answer`, conflict review through the CLI and MCP, `human_only`, commit-trailer links. | `demo/m4.sh`: an agent goes from `next` to `handoff`; a human answer arrives as a notice; a new session resumes; a conflict is resolved; a `human_only` refusal; `link scan`. | T-0061 to T-0068 |
| **M5 Dogfood** | `matyan import` of `tasks/*.md`; Matyan tracks its own development on `matyan-data`. | `demo/m5.sh`: import a copy of `tasks/`, then `list`, `next`, `show`. | T-0069 to T-0071 |
| **M6 Human UI** | The TUI of D13: board, detail, inbox, conflict review (keep, ours, theirs, edit, delete), sync key, status bar. | `demo/m6.sh`: a seeded project with a conflict and an ask, opened in `matyan ui`. | T-0072 to T-0075 |

## Wave table

In the table, `core/src/hlc.rs` means `crates/matyan-core/src/hlc.rs`, and likewise for `store/`, `index/`, `git/`, `engine/`, `mcp/` and `cli/`. Other paths are relative to the repository root.

| Wave | Task | Owns | Waits for |
|---|---|---|---|
| 0 | T-0014 Rust toolchain (human) | nothing in the repo | Gate 3 |
| 1 | T-0015 Workspace and stubs | `Cargo.lock`, `rust-toolchain.toml`, `rustfmt.toml`, `clippy.toml`, `.gitignore`; every `Cargo.toml`, `lib.rs`, `main.rs`, `mod.rs`, `error.rs`; `cli/src/cli.rs`; the first stub of every `src/` file below | T-0014 |
| 2 | T-0016 CI | `.github/workflows/ci.yml`, `scripts/check.sh`, `.gitattributes` | T-0015 |
| 3 | T-0017 M0 checkpoint | `demo/m0.sh`, `README.md` | T-0015, T-0016 |
| 4 | T-0018 Canonical JSON, hashes | `core/src/canonical.rs`, `core/src/hash.rs` | T-0017 |
| 4 | T-0019 HLC, file names | `core/src/hlc.rs` | T-0017 |
| 4 | T-0020 merge3 | `core/src/merge3.rs` | T-0017 |
| 4 | T-0029 Manifest, locations | `store/src/{manifest,location,discover,paths}.rs`, `store/tests/manifest.rs` | T-0017 |
| 4 | T-0030 Atomic IO, locks, replica ID | `store/src/{atomic,lock,statedir}.rs`, `store/tests/atomic_lock.rs` | T-0017 |
| 4 | T-0033 Git runner, branch plumbing | `git/src/{run,repo,orphan,inspect}.rs`, `git/tests/local.rs` | T-0017 |
| 5 | T-0021 Model, validation | `core/src/{model,validate}.rs`, `core/tests/validate.rs` | T-0018, T-0019 |
| 5 | T-0031 Config, trust | `store/src/{home,trust}.rs`, `store/tests/home_trust.rs` | T-0030 |
| 6 | T-0022 Fold skeleton | `core/src/{state,causal}.rs`, `core/src/fold/{mod,lww,sets,notes}.rs`, `core/tests/fold_basic.rs`; the hook stubs in the four fold files of wave 7 | T-0021 |
| 6 | T-0032 Change files | `store/src/changes.rs`, `store/tests/changes.rs` | T-0021, T-0030 |
| 7 | T-0023 Description fold | `core/src/fold/desc.rs`, `core/tests/fold_desc.rs` | T-0020, T-0022 |
| 7 | T-0024 Claim fold | `core/src/fold/claims.rs`, `core/tests/fold_claims.rs` | T-0022 |
| 7 | T-0025 Conflicts, resolution | `core/src/fold/conflicts.rs`, `core/tests/fold_conflicts.rs` | T-0022 |
| 7 | T-0026 Project, settings, derived | `core/src/fold/project.rs`, `core/src/{settings,derived}.rs`, `core/tests/project_derived.rs` | T-0022 |
| 7 | T-0034 Index ingest | `index/src/{schema,ingest,refold}.rs`, `index/tests/ingest.rs` | T-0022 |
| 8 | T-0027 Vector runner | `core/tests/vectors.rs` | T-0023 to T-0026 |
| 8 | T-0028 Property tests | `core/tests/convergence.rs`, `core/tests/gen/mod.rs`, `core/tests/convergence.proptest-regressions` | T-0023 to T-0026 |
| 8 | T-0035 Index queries | `index/src/query.rs`, `index/tests/query.rs` | T-0026, T-0034 |
| 8 | T-0036 Search, rebuild | `index/src/{search,rebuild}.rs`, `index/tests/search.rs` | T-0034 |
| 8 | T-0037 Engine open | `engine/src/{clock,open,init,reconcile,refresh}.rs`, `engine/tests/open_init.rs`, `engine/tests/common/mod.rs` | T-0029, T-0031 to T-0034 |
| 9 | T-0038 Engine writes | `engine/src/{actor,ids,write,edit,rules}.rs`, `engine/tests/write.rs` | T-0026, T-0037 |
| 9 | T-0039 Engine reads | `engine/src/{read,dto}.rs`, `engine/tests/read.rs` | T-0035 to T-0037 |
| 10 | T-0040 Views | `engine/src/views.rs`, `engine/tests/views.rs` | T-0038, T-0039 |
| 10 | T-0042 CLI basics | `cli/src/output.rs`, `cli/src/cmd/{init,trust,create,show,list}.rs`, `cli/tests/cli_basic.rs` | T-0038, T-0039 |
| 11 | T-0041 View edits | `engine/src/viewedit.rs`, `engine/tests/viewedit.rs` | T-0040 |
| 11 | T-0043 CLI update and more | `cli/src/cmd/{update,comment,search,views,config}.rs`, `cli/tests/cli_edit.rs` | T-0042 |
| 12 | T-0044 M1 checkpoint | `demo/m1.sh`, `README.md` | T-0027, T-0028, T-0041, T-0043 |
| 13 | T-0045 MCP skeleton | `mcp/src/{server,identity,errors,format}.rs`, `mcp/src/notices/{mod,trust,conflicts,views}.rs`, `mcp/src/tools/mod.rs`, `mcp/tests/protocol.rs`, `mcp/tests/common/{client,example_project}.rs`, `cli/src/cmd/mcp.rs`, `cli/tests/mcp_stdio.rs` | T-0044 |
| 14 | T-0046 get, search | `mcp/src/tools/{get,search}.rs`, `mcp/tests/read_tools.rs` | T-0045 |
| 14 | T-0047 create, update, comment | `mcp/src/tools/{create,update,comment}.rs`, `mcp/tests/write_tools.rs` | T-0045 |
| 14 | T-0048 next, claim, release, sync | `engine/src/claims.rs`, `engine/tests/claims.rs`, `mcp/src/tools/{next,claim,release,sync}.rs`, `mcp/tests/claim_tools.rs` | T-0045 |
| 14 | T-0049 handoff, resume, ask_human | `engine/src/handoff.rs`, `engine/tests/handoff_basic.rs`, `mcp/src/tools/{handoff,resume,ask_human}.rs`, `mcp/tests/session_tools.rs` | T-0045 |
| 15 | T-0050 Token budgets | `mcp/tests/token_budget.rs`, `mcp/src/format.rs` (edit) | T-0046 to T-0049 |
| 15 | T-0051 Concurrency | `engine/tests/concurrency.rs`, `cli/tests/mcp_multi_agent.rs` | T-0048 |
| 16 | T-0052 M2 checkpoint | `demo/m2.sh`, `demo/mcp_session.py`, `README.md` | T-0050, T-0051 |
| 17 | T-0053 Git commit, fetch, merge | `git/src/{commit,fetch,merge}.rs`, `git/tests/exchange.rs` | T-0033, T-0052 |
| 17 | T-0054 Git push, status, clone | `git/src/{push,status,remote,clone}.rs`, `git/tests/push.rs` | T-0033, T-0052 |
| 18 | T-0055 Sync and gate | `engine/src/sync.rs`, `engine/tests/sync.rs`, `engine/tests/common/machines.rs` | T-0053, T-0054 |
| 18 | T-0056 Repo mode | `engine/src/repo_mode.rs`, `engine/tests/repo_mode.rs`, `engine/src/open.rs` (edit) | T-0054 |
| 19 | T-0057 Status, doctor | `engine/src/{status,doctor}.rs`, `engine/tests/status_doctor.rs`, `cli/src/cmd/{sync,status,doctor}.rs`, `cli/tests/cli_sync.rs`, `mcp/src/notices/sync.rs`, `mcp/src/tools/sync.rs` (edit) | T-0055 |
| 19 | T-0058 Multi-machine tests | `engine/tests/sync_multi.rs` | T-0055, T-0056 |
| 19 | T-0059 Sync before claim | `engine/tests/sync_before_claim.rs`, `engine/src/claims.rs` (edit), `mcp/src/tools/{claim,next}.rs` (edit) | T-0048, T-0055 |
| 20 | T-0060 M3 checkpoint | `demo/m3.sh`, `README.md` | T-0057 to T-0059 |
| 21 | T-0061 Dependencies | `engine/src/deps.rs`, `engine/tests/deps.rs`, `cli/src/cmd/next.rs`, `cli/tests/cli_next.rs`, `engine/src/edit.rs` (edit), `mcp/src/tools/next.rs` (edit) | T-0060 |
| 21 | T-0062 Claim leases, notices | `engine/tests/claims_lease.rs`, `mcp/src/notices/claims.rs`, `mcp/tests/claim_notices.rs`, `cli/src/cmd/claim.rs`, `cli/tests/cli_claims.rs`, `engine/src/claims.rs` (edit), `mcp/src/tools/{claim,release}.rs` (edit) | T-0060 |
| 21 | T-0063 Handoff, resume | `engine/tests/handoff.rs`, `mcp/tests/resume.rs`, `cli/src/cmd/{handoff,resume,prime}.rs`, `cli/tests/cli_prime.rs`, `engine/src/handoff.rs` (edit), `mcp/src/tools/{handoff,resume}.rs` (edit) | T-0060 |
| 21 | T-0064 Inbox, answer | `engine/src/inbox.rs`, `engine/tests/inbox.rs`, `mcp/src/notices/answers.rs`, `mcp/tests/answers.rs`, `cli/src/cmd/{inbox,ask,answer}.rs`, `cli/tests/cli_inbox.rs`, `mcp/src/tools/ask_human.rs` (edit) | T-0060 |
| 21 | T-0065 Conflict review | `engine/src/resolve.rs`, `engine/tests/resolve.rs`, `cli/src/cmd/{conflicts,resolve}.rs`, `cli/tests/cli_resolve.rs`, `mcp/tests/resolve_tool.rs`, `mcp/src/tools/update.rs` (edit), `cli/src/cmd/update.rs` (edit) | T-0060 |
| 21 | T-0066 Human-only rules | `engine/tests/rules.rs`, `mcp/tests/human_only.rs`, `engine/src/rules.rs` (edit) | T-0060 |
| 21 | T-0067 Link scan | `git/src/log.rs`, `git/tests/log.rs`, `engine/src/links.rs`, `engine/tests/links.rs`, `cli/src/cmd/link.rs` | T-0060 |
| 22 | T-0068 M4 checkpoint | `demo/m4.sh`, `README.md`, `demo/mcp_session.py` (edit) | T-0061 to T-0067 |
| 23 | T-0069 Import | `engine/src/import.rs`, `engine/tests/import.rs`, `engine/tests/fixtures/tasks/`, `cli/src/cmd/import.rs`, `engine/src/read.rs` (edit) | T-0068 |
| 24 | T-0070 Track itself | `.matyan.toml`, `.mcp.json`, `CLAUDE.md`, `tasks/README.md`, `tasks/BOARD.md` | T-0069 |
| 25 | T-0071 M5 checkpoint | `demo/m5.sh`, `README.md` | T-0070 |
| 26 | T-0072 TUI shell | `cli/src/cmd/ui.rs`, `cli/src/ui/{mod,app,keys,statusbar,sync}.rs` | T-0071 |
| 27 | T-0073 Board, detail | `cli/src/ui/{board,detail}.rs` | T-0072 |
| 27 | T-0074 Inbox, conflicts | `cli/src/ui/{inbox,conflict}.rs` | T-0072 |
| 28 | T-0075 M6 checkpoint | `demo/m6.sh`, `README.md` | T-0073, T-0074 |

Checkpoint tasks also update `tasks/LOG.md` and `tasks/BOARD.md`; the coordinator owns those files throughout.

## Critical path

29 waves (0 to 28), with up to 7 tasks in parallel (wave 21; wave 4 has 6). The longest chain:

T-0014 → T-0015 → T-0016 → T-0017 → T-0018 → T-0021 → T-0022 → T-0034 → T-0037 → T-0039 → T-0042 → T-0043 → T-0044 → T-0045 → T-0048 → T-0050 → T-0052 → T-0053 → T-0055 → T-0058 → T-0060 → (any M4 task) → T-0068 → T-0069 → T-0070 → T-0071 → T-0072 → T-0073 → T-0075.

- In M1, several chains from T-0022 to T-0044 are equally long: through the index and engine open (T-0034, T-0037) or through settings and queries (T-0026, T-0035), then through the CLI (T-0042, T-0043) or through writes and views (T-0038, T-0040, T-0041). A slip in any of them delays M1. The biggest tasks on them are T-0022, T-0037 and T-0038; give them the strongest agents.
- The seven checkpoints are on the critical path: prompt approvals shorten the project more than anything else.
- **Pulling work forward**, if the human allows milestones to overlap: T-0053 and T-0054 (git commit, fetch, merge, push and clone) need only T-0033 and could run in waves 5 to 12; T-0069 (import) needs only the M1 engine; T-0072 (TUI shell) needs only the M1 read API, apart from its sync key. Together that removes about three waves.

## Not planned yet

Release builds and installers (including a static musl Linux binary), auto-sync, a daemon (D3), a web board (D13), snapshots and compaction (D18), and checking change files against the JSON Schemas in `docs/spec/schemas/` in CI. After M5 these become Matyan tickets.
