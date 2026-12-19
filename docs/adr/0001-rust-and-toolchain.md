---
id: ADR-0001
title: Rust as the implementation language, with its toolchain
status: accepted
date: 2026-12-20
tasks: [T-0004]
supersedes: []
superseded_by:
---
## Context
Open question 1 in the brief: Go or Rust, built as one static binary for Linux, macOS and Windows. The human is a C++ engineer. On 2026-12-20 the human chose Rust ([clarifications.md](../architecture/clarifications.md)). This ADR records that choice and the toolchain that follows from it: crates, edition, minimum Rust version, and how release binaries are built.

What the toolchain must cover: a SQLite binding (the index), an MCP server SDK (stdio), JSON and TOML, property tests, CLI parsing, and git access. The brief requires network git operations to shell out to `git`.

## Options
### A. Go
Pros: fast builds; easy cross-compiling with `CGO_ENABLED=0`; pure-Go SQLite drivers exist, so no C compiler is needed; an official MCP SDK exists. Cons: a garbage-collected runtime; a weaker type system for modelling op types and fold states; idioms further from C++.

### B. Rust
Pros: enums and exhaustive matching fit the op schema and the fold; no garbage collector; ownership and RAII are familiar to a C++ engineer; mature crates for every need below; an official MCP SDK (`rmcp`). Cons: slower builds; the bundled SQLite is C code, so every target needs a C compiler; fully static Linux binaries need the musl target; a steeper learning curve for contributors.

## Decision
B, Rust. Decided by the human on 2026-12-20.

Toolchain:
- Edition 2024. The workspace sets `rust-version = "1.100"` and `rust-toolchain.toml` pins 1.100.1, so every agent and CI runner builds with the same compiler. The hard floor is 1.89, the first stable release with `std::fs::File::lock`, which the write lock relies on ([ADR-0003](0003-no-daemon-in-v1.md)).
- Crates, each for a stated need (the reasons are also written next to each entry in the workspace `Cargo.toml`):
  - `serde`, `serde_json`: parse change files and MCP messages. Canonical JSON (format.md section 4.1) is written by a small serializer of our own in `matyan-core`, so its escaping and number rules are exact.
  - `sha2`: change IDs and conflict IDs.
  - `toml`: the manifest and the global config.
  - `rusqlite` with the `bundled` feature: the index ([ADR-0016](0016-sqlite-index.md)).
  - `rmcp`: the official Rust MCP SDK. It brings `tokio` and `schemars`, which are used only in `matyan-mcp`.
  - `clap`: CLI parsing.
  - `ratatui` with its `crossterm` backend: the TUI ([ADR-0013](0013-human-ui-tui.md)).
  - `getrandom`: OS randomness for ticket and replica IDs.
  - `thiserror` (library errors) and `anyhow` (error context in the binary).
  - `proptest` and `tempfile` (tests only): convergence property tests, and throwaway repos and state directories.
- No git library. The `git` CLI does everything, local operations included ([ADR-0020](0020-sync-procedure.md)); users need git 2.31 or later. `git2` (libgit2, C) and `gix` were rejected: a second code path, and a library does not pick up the user's credential helpers and SSH setup the way `git` does.
- Any further dependency is explained when it is added (brief, section 7).

Build and release:
- One binary, `matyan`, with the subcommands `mcp` and `ui`.
- Targets: Linux x86_64 and aarch64 (musl, static), macOS x86_64 and aarch64, Windows x86_64 (MSVC).
- Each OS builds on its own CI runner, so the bundled SQLite compiles with the native C compiler. Linux uses the musl target with `musl-gcc`; aarch64 Linux may need `cargo zigbuild` or a native arm runner.
- Release profile: `lto = "thin"`, `codegen-units = 1`, `strip = true`. Binary size is measured in M1, not promised here.

## Consequences
- Easier: the fold is typed end to end; an unhandled op type is a compile error; property tests are cheap to write.
- Harder: build times; a C compiler on every target. Async code is confined to `matyan-mcp`, so the engine API stays synchronous and the MCP server calls it from blocking tasks.
- Follow-up: a CI matrix for the three OSes that also builds with the minimum Rust version; release builds for the targets above; measure the binary size and the token size of MCP responses (brief, section 6).
