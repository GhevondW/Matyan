---
id: T-0042
title: CLI output, init, trust, create, show and list
status: todo
milestone: M1
depends_on: [T-0038, T-0039]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The first human-facing commands, and the output conventions every later command reuses.

## Acceptance criteria
- [ ] `output.rs`: human output (aligned tables; color only on a terminal and without `NO_COLOR`), `--json` from the engine's shapes, and errors and exit codes as `docs/spec/cli.md` defines them (error codes shared with MCP).
- [ ] `matyan init`, `trust`, `create`, `show` and `list` with the flags and output of cli.md.
- [ ] An untrusted project: on a terminal the CLI asks the human to confirm; without one it exits with an error telling them to run `matyan trust` (D17).
- [ ] `crates/matyan-cli/tests/cli_basic.rs` runs the built binary with a temp `MATYAN_HOME`: `init` in `dir:` mode and in `branch:` mode inside a temp git repo; `create`, `show` and `list` in text and JSON; the untrusted flow; exit codes.
- [ ] `scripts/check.sh` passes.

## Notes
**Lane:** cli. **Owns:** `crates/matyan-cli/src/output.rs`, `src/cmd/init.rs`, `src/cmd/trust.rs`, `src/cmd/create.rs`, `src/cmd/show.rs`, `src/cmd/list.rs`, `tests/cli_basic.rs`.
The command tree in `cli.rs` belongs to T-0015; each command's flags live in the `Args` type of its own module.
**Read:** `docs/spec/cli.md`.

## Handoff
Not started.
