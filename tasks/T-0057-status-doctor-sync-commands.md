---
id: T-0057
title: Status, doctor and the sync commands
status: todo
milestone: M3
depends_on: [T-0055]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Sync status always visible (brief section 4), a `doctor` that explains invalid data (D9), and the CLI and MCP faces of sync.

## Acceptance criteria
- [ ] `status.rs`: the fields of runtime.md's status section (pending changes, unpushed and incoming as of the last fetch, last fetch time, remote, data mode); no network; under 50 ms with 10,000 changes.
- [ ] `doctor.rs`: works even when the project refuses to open; lists every invalid, missing or changed file with its reason; checks git (present, version), the data dir and bare clone, a checked-out data branch, the index (schema, agreement with the files), trust, clock skew and leftover temp files; `--fix` and `--rebuild` do the repairs runtime.md's failure-mode table lists; every finding has a fix hint.
- [ ] `matyan sync`, `matyan status` and `matyan doctor` per `docs/spec/cli.md`, text and `--json`, with its exit codes; the MCP `sync` tool returns the report in the format of `docs/spec/mcp.md`; `notices/sync.rs` sends `sync_refused` and `sync_stale`.
- [ ] `crates/matyan-engine/tests/status_doctor.rs` and `crates/matyan-cli/tests/cli_sync.rs`: counts before and after commit, fetch and push; doctor on a project with an invalid file, a missing file restored by `--fix`, a CRLF-converted file and a stale index; the notices once per session.
- [ ] `scripts/check.sh` passes.

## Notes
**Lane:** sync-c.
**Read:** `docs/spec/runtime.md` (status, failure modes); `docs/spec/cli.md`; `docs/spec/mcp.md` (`sync`, notices).
**Owns:** `crates/matyan-engine/src/status.rs`, `src/doctor.rs`, `tests/status_doctor.rs`; `crates/matyan-cli/src/cmd/sync.rs`, `src/cmd/status.rs`, `src/cmd/doctor.rs`, `tests/cli_sync.rs`; `crates/matyan-mcp/src/notices/sync.rs`; edits `crates/matyan-mcp/src/tools/sync.rs`.

## Handoff
Not started.
