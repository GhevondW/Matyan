# Board

> **Frozen since 2026-12-20:** Matyan tracks this project now (`matyan list`). This is the last state of the task files.

Index of every task. Update it whenever a task's title, status or milestone changes. Format: [README.md](README.md). Milestones and parallel waves: [docs/plan.md](../docs/plan.md).

| ID | Title | Status | Milestone |
|---|---|---|---|
| [T-0001](T-0001-bootstrap-repo.md) | Bootstrap the repository skeleton and task tracking | done | P0 |
| [T-0002](T-0002-clarifying-questions.md) | Ask the Phase 1 clarifying questions and record the answers | done | P1 |
| [T-0003](T-0003-prior-art-survey.md) | Survey prior art and summarize what to copy and avoid | done | P1 |
| [T-0004](T-0004-language-and-license.md) | Record the Rust decision and choose the toolchain and license | done | P1 |
| [T-0005](T-0005-process-model.md) | Decide the process model and worktree discovery | done | P1 |
| [T-0006](T-0006-op-storage-and-format-evolution.md) | Design op storage, IDs, compaction and format evolution | done | P1 |
| [T-0007](T-0007-hlc-and-ordering.md) | Design the HLC, op ordering and clock-skew handling | done | P1 |
| [T-0008](T-0008-text-merge-and-claims.md) | Design description-text merge and claim leases | done | P1 |
| [T-0009](T-0009-repo-connection-and-manifest.md) | Design repo connection, the manifest and trust | done | P1 |
| [T-0010](T-0010-views-and-human-ui.md) | Design generated views and choose the human UI | done | P1 |
| [T-0011](T-0011-sync-and-failure-modes.md) | Detail the sync procedure, validity gate and failure modes | done | P1 |
| [T-0012](T-0012-architecture-and-gate-1.md) | Consolidate ARCHITECTURE.md and prepare Gate 1 | done | P1 |
| [T-0013](T-0013-conflict-review-and-resolution.md) | Design semantic conflict review and resolution | done | P1 |
| [T-0014](T-0014-install-rust-toolchain.md) | Install the Rust toolchain on the development machine | done | M0 |
| [T-0015](T-0015-cargo-workspace-and-stubs.md) | Create the Cargo workspace with stub crates and the module tree | done | M0 |
| [T-0016](T-0016-ci-three-os.md) | Set up CI on Linux, macOS and Windows | done | M0 |
| [T-0017](T-0017-m0-checkpoint.md) | M0 checkpoint with demo script | done | M0 |
| [T-0018](T-0018-canonical-json-and-hashes.md) | Canonical JSON and content hashes | done | M1 |
| [T-0019](T-0019-hlc-and-file-names.md) | Hybrid logical clock and change file names | done | M1 |
| [T-0020](T-0020-merge3.md) | Line-based three-way merge | done | M1 |
| [T-0021](T-0021-change-model-and-validation.md) | Change model, parsing and validation | done | M1 |
| [T-0022](T-0022-fold-skeleton-lww-sets-notes.md) | Fold skeleton with causality, LWW fields, sets and notes | done | M1 |
| [T-0023](T-0023-description-fold.md) | Description fold with revisions and desc conflicts | done | M1 |
| [T-0024](T-0024-claim-fold.md) | Claim fold with leases and claim conflicts | done | M1 |
| [T-0025](T-0025-delete-create-conflicts-and-resolution.md) | Delete and create conflicts and conflict resolution | done | M1 |
| [T-0026](T-0026-project-state-settings-derived.md) | Project state, settings and query-time derivations | done | M1 |
| [T-0027](T-0027-test-vector-runner.md) | Golden test-vector runner | done | M1 |
| [T-0028](T-0028-convergence-property-tests.md) | Convergence property tests under shuffles and partitions | done | M1 |
| [T-0029](T-0029-manifest-discovery-locations.md) | Manifest, discovery and data locations | done | M1 |
| [T-0030](T-0030-atomic-io-lock-state-dirs.md) | Atomic file writes, locks and the replica ID | done | M1 |
| [T-0031](T-0031-global-config-and-trust.md) | Global config and the trust store | done | M1 |
| [T-0032](T-0032-change-file-io.md) | Change file scanning, reading and writing | done | M1 |
| [T-0033](T-0033-git-runner-and-branch-plumbing.md) | Git runner and data-branch plumbing for branch mode | done | M1 |
| [T-0034](T-0034-index-schema-ingest-refold.md) | SQLite index schema, ingest and per-ticket refold | done | M1 |
| [T-0035](T-0035-index-queries.md) | Index queries for list, get, next, inbox and conflicts | done | M1 |
| [T-0036](T-0036-search-and-rebuild.md) | Full-text search and index rebuild | done | M1 |
| [T-0037](T-0037-engine-open-init-refresh.md) | Engine open, init and refresh | done | M1 |
| [T-0038](T-0038-engine-write-path.md) | Engine change builder and write operations | done | M1 |
| [T-0039](T-0039-engine-read-api.md) | Engine read API and output shapes | done | M1 |
| [T-0040](T-0040-generated-views.md) | Generated Markdown views | done | M1 |
| [T-0041](T-0041-hand-edited-views.md) | Hand-edited views turned into changes | done | M1 |
| [T-0042](T-0042-cli-output-init-create-show-list.md) | CLI output, init, trust, create, show and list | done | M1 |
| [T-0043](T-0043-cli-update-comment-search-views-config.md) | CLI update, comment, search, views and config | done | M1 |
| [T-0044](T-0044-m1-checkpoint.md) | M1 checkpoint with demo script | done | M1 |
| [T-0045](T-0045-mcp-server-skeleton.md) | MCP server skeleton, actor identity and notices | done | M2 |
| [T-0046](T-0046-mcp-get-search.md) | MCP read tools get and search | done | M2 |
| [T-0047](T-0047-mcp-create-update-comment.md) | MCP write tools create, update and comment | done | M2 |
| [T-0048](T-0048-mcp-next-claim-release-sync.md) | MCP next, claim, release and sync tools with engine claims | done | M2 |
| [T-0049](T-0049-mcp-handoff-resume-ask-human.md) | MCP handoff, resume and ask_human tools | done | M2 |
| [T-0050](T-0050-mcp-token-budgets.md) | MCP response token budgets | done | M2 |
| [T-0051](T-0051-many-agents-concurrency-tests.md) | Many agents on one machine concurrency tests | done | M2 |
| [T-0052](T-0052-m2-checkpoint.md) | M2 checkpoint with demo script | done | M2 |
| [T-0053](T-0053-git-commit-fetch-inspect-merge.md) | Git plumbing commit, fetch and union merge | done | M3 |
| [T-0054](T-0054-git-push-status-clone.md) | Git push, unpushed status and bare data-repo clone | done | M3 |
| [T-0055](T-0055-engine-sync-validity-gate.md) | Engine sync procedure with the validity gate | done | M3 |
| [T-0056](T-0056-repo-mode-and-pointer-manifests.md) | Repo mode and pointer manifests | done | M3 |
| [T-0057](T-0057-status-doctor-sync-commands.md) | Status, doctor and the sync commands | done | M3 |
| [T-0058](T-0058-multi-machine-sync-tests.md) | Multi-machine sync tests with local bare repos | done | M3 |
| [T-0059](T-0059-sync-before-claim.md) | Sync before claim | done | M3 |
| [T-0060](T-0060-m3-checkpoint.md) | M3 checkpoint with demo script | done | M3 |
| [T-0061](T-0061-dependencies-and-ready-work.md) | Dependencies and ready work end to end | done | M4 |
| [T-0062](T-0062-claim-leases-and-claim-loss-notices.md) | Claim leases, takeover and claim-loss notices | done | M4 |
| [T-0063](T-0063-handoff-and-resume.md) | Handoff and resume across sessions | done | M4 |
| [T-0064](T-0064-inbox-ask-human-answer.md) | Inbox, ask_human and answer | done | M4 |
| [T-0065](T-0065-conflict-review-cli-mcp.md) | Conflict review and resolution via CLI and MCP | done | M4 |
| [T-0066](T-0066-human-only-and-status-rules.md) | Human-only transitions and status rules | done | M4 |
| [T-0067](T-0067-commit-trailer-links.md) | Commit-trailer links with link scan | done | M4 |
| [T-0068](T-0068-m4-checkpoint.md) | M4 checkpoint with demo script | done | M4 |
| [T-0069](T-0069-import-tasks-markdown.md) | Import of tasks Markdown files | done | M5 |
| [T-0070](T-0070-matyan-tracks-itself.md) | Switch Matyan to track itself | done | M5 |
| [T-0071](T-0071-m5-checkpoint.md) | M5 checkpoint with demo script | done | M5 |
| [T-0072](T-0072-tui-shell-status-bar-sync.md) | TUI app shell, status bar and sync key | done | M6 |
| [T-0073](T-0073-tui-board-and-detail.md) | TUI board and ticket detail | done | M6 |
| [T-0074](T-0074-tui-inbox-and-conflict-review.md) | TUI inbox and conflict review | done | M6 |
| [T-0075](T-0075-m6-checkpoint.md) | M6 checkpoint with demo script | done | M6 |
| [T-0076](T-0076-integration-polish.md) | Integration polish after the M2, M3 and M6 merges | done | M4 |
