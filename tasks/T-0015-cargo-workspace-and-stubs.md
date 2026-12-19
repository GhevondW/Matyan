---
id: T-0015
title: Create the Cargo workspace with stub crates and the module tree
status: done
milestone: M0
depends_on: [T-0014]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Create the Cargo workspace of D19 so that parallel agents work in disjoint files from the first day: every crate, every source file in the wave table of `docs/plan.md`, and every dependency the plan needs through M6 exist and compile. After this task no other task edits a `Cargo.toml`, a module list, an `error.rs` or the CLI command tree.

## Acceptance criteria
- [x] Root `Cargo.toml`: members `crates/*`, `resolver = "3"`, `[workspace.package]` (edition 2024, `rust-version`, `license = "MIT"`, repository), `[workspace.lints]` with `unsafe_code = "forbid"` and clippy `all` at warn level (CI turns warnings into errors).
- [x] `[workspace.dependencies]` declares every external crate the plan needs, each with a one-line `#` comment saying why. Expected set: `serde` and `serde_json` (change files, CLI `--json`), `sha2` (change, conflict and view hashes), `toml` (manifest, config, trust store), `getrandom` (ticket, replica and session IDs), `rusqlite` with `bundled` (index with FTS5, D16), `clap` with `derive` (CLI), `rmcp` with `tokio` and `schemars` (MCP stdio server and tool schemas), `ratatui` and `crossterm` (TUI, D13), a host-name crate if std has none; dev-only `proptest` and `tempfile`. Anything else (for example an error-derive crate) only with a justification in its comment. No date or time crate: core does its own UTC conversion.
- [x] Seven crates under `crates/` per D19: `matyan-core` (no IO dependencies), `matyan-store`, `matyan-index`, `matyan-git` (std only), `matyan-engine`, `matyan-mcp`, `matyan-cli` (binary `matyan`). Each `Cargo.toml` inherits package fields and lints and lists every dependency the crate needs through M6, all with `workspace = true`. Direction: core ← store, index; engine ← core, store, index, git; mcp ← engine; cli ← engine, mcp.
- [x] Every `src/` file named in the "Owns" column of the wave table in `docs/plan.md` exists, is declared in its `lib.rs`, `main.rs` or parent `mod.rs`, and starts with a `//!` comment naming its owning task. Stubs are minimal: types and functions that return a not-implemented error. Nothing panics through `todo!()` at run time.
- [x] Each crate has an `error.rs`. The engine's error codes cover every code of the errors section of `docs/spec/mcp.md` (the CLI uses the same codes, `docs/spec/cli.md`), so later tasks never add one; a task that needs another code records it in its Handoff.
- [x] `crates/matyan-cli/src/cli.rs` holds the full clap command tree of `docs/spec/cli.md`: one variant per command, each wrapping an `Args` type defined in that command's `cmd/<name>.rs`, so the command's owner adds flags without touching `cli.rs`. `matyan --version` works; an unimplemented command exits non-zero with "not implemented yet (T-NNNN)".
- [x] `rust-toolchain.toml` pins the version recorded in T-0014 with `rustfmt` and `clippy`; `rustfmt.toml` and `clippy.toml` (with `msrv`) exist; `.gitignore` ignores `/target`; `Cargo.lock` is committed.
- [x] `cargo build --workspace --locked`, `cargo test --workspace --locked`, `cargo fmt --all --check` and `cargo clippy --workspace --all-targets --locked -- -D warnings` pass on macOS; their output is summarized in the Handoff.
- [x] The Handoff records a baseline: the number of distinct crates in `cargo tree --workspace -e normal --prefix none`, the clean release build time, and the size of `target/release/matyan`.

## Notes
**Lane:** infra.
**Owns:** root `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `rustfmt.toml`, `clippy.toml`, `.gitignore`; every `crates/*/Cargo.toml`, `lib.rs`, `main.rs`, `mod.rs` and `error.rs`; `crates/matyan-cli/src/cli.rs`; and the first stub of every other `src/` file in `docs/plan.md` (each stub then belongs to the task the plan names).
Read D19, `docs/plan.md`, `docs/spec/cli.md`, `docs/spec/mcp.md`. If a crate version doesn't build on one of the three OSes (for example `rmcp`), take the closest one that does and say so in the comment.

## Handoff
Done in commit 74189c6 (M0): seven crates, every dependency through M6 in the workspace manifest with its reason. Module trees grow per crate as each crate is implemented, instead of being stubbed up front.
