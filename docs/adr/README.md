# Architecture decision records

One file per significant decision: `docs/adr/NNNN-short-title.md`, numbered from `0001` in the order written. Numbers are never reused.

## Status

| Status | Meaning |
|---|---|
| `proposed` | Written, waiting for the human's approval. Every ADR starts here. |
| `accepted` | Approved by the human. Only the human's approval moves an ADR here. |
| `rejected` | Considered and turned down; kept for the record. |
| `superseded` | Replaced by a later ADR, named in `superseded_by`. |

An accepted ADR is not rewritten. To change a decision, write a new ADR that supersedes it.

## Index

| ADR | Title | Status |
|---|---|---|
| [ADR-0001](0001-rust-and-toolchain.md) | Rust as the implementation language, with its toolchain | accepted |
| [ADR-0002](0002-mit-license.md) | Keep the MIT license | accepted |
| [ADR-0003](0003-no-daemon-in-v1.md) | No daemon in v1; every process links the engine and coordinates through a file lock | accepted |
| [ADR-0004](0004-change-files.md) | One immutable, content-addressed change file per atomic edit | accepted |
| [ADR-0005](0005-hybrid-logical-clock.md) | Hybrid logical clock, total order and clock skew | accepted |
| [ADR-0006](0006-causality-with-seen-vectors.md) | Causality through per-change seen vectors and per-replica IDs | accepted |
| [ADR-0007](0007-merge-rules.md) | Per-field merge rules, description merge and claim leases | accepted |
| [ADR-0008](0008-semantic-conflicts-and-inbox.md) | Semantic conflicts are recorded by the fold and reviewed in the inbox | accepted |
| [ADR-0009](0009-validity-gate.md) | A validity gate that fails closed on any invalid change file | accepted |
| [ADR-0010](0010-manifest.md) | The manifest is .matyan.toml, found by walking up | accepted |
| [ADR-0011](0011-local-state-layout.md) | Local state layout; branch-mode data is written through git plumbing, never checked out | accepted |
| [ADR-0012](0012-generated-views.md) | Generated Markdown views with hash-based detection of hand edits | accepted |
| [ADR-0013](0013-human-ui-tui.md) | The human UI is a TUI | accepted |
| [ADR-0014](0014-format-versioning.md) | Format versioning with a per-change version and an upgrade-to-sync gate | accepted |
| [ADR-0015](0015-ticket-ids.md) | Random short ticket IDs with a project prefix | accepted |
| [ADR-0016](0016-sqlite-index.md) | SQLite as the local, disposable index | accepted |
| [ADR-0017](0017-trust.md) | Trust on first use for projects this machine did not create | accepted |
| [ADR-0018](0018-no-compaction-in-v1.md) | No compaction or snapshots in v1 | accepted |
| [ADR-0019](0019-workspace-layout.md) | A Cargo workspace of eight crates around a pure core | accepted |
| [ADR-0020](0020-sync-procedure.md) | Explicit sync through the git CLI, with plumbing merges and short locks | accepted |
| [ADR-0021](0021-mcp-tool-surface.md) | Twelve agent tools over MCP and the CLI, with compare-and-set guards | accepted |
| [ADR-0022](0022-review-hardening.md) | Hardening from the code review (agent trust, unsafe paths, lasting blocks, status names) | proposed |

## Template

````markdown
---
id: ADR-NNNN
title: Short decision title
status: proposed
date: YYYY-MM-DD
tasks: [T-NNNN]
supersedes: []
superseded_by:
---
## Context
What forces the decision: requirements from the brief, constraints, what we learned.

## Options
### A. Option name
How it works. Pros. Cons.

### B. Option name
How it works. Pros. Cons.

## Decision
The option chosen and the main reasons. While the ADR is proposed, this is the recommendation.

## Consequences
What gets easier, what gets harder, and what follow-up work it creates.
````
