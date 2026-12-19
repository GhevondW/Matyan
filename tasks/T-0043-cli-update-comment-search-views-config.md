---
id: T-0043
title: CLI update, comment, search, views and config
status: done
milestone: M1
depends_on: [T-0042]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The rest of the single-machine CLI of M1: changing tickets, comments, search, the views command and project settings.

## Acceptance criteria
- [x] `matyan update` with the flags of `docs/spec/cli.md` for fields, labels, dependencies, links, extra fields, the description (`--desc`, `--desc-file`, `--append`, `--replace`), editing in the editor in the view format (`-e`), `--delete` and `--restore`, and the stale-write guards; one call is one change. Its conflict flags (`--resolve`, `--choice`, `--pick`) answer "not implemented yet (T-0065)".
- [x] `matyan comment`, `matyan search`, `matyan views` (`path`, `regen`) and `matyan config` (`get`, `set`, `--file`, `list`, `--machine`) per cli.md, with the validation of well-known keys it describes, in text and `--json`.
- [x] `crates/matyan-cli/tests/cli_edit.rs`: each command's effect checked with `show --json`; the editor path with an editor command that writes fixed text (skipped on Windows, with a note); a guard mismatch gives the stale-write error and exit code; `views regen` rewrites nothing when nothing changed; config round trip, including `--machine`.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** cli. **Owns:** `crates/matyan-cli/src/cmd/update.rs`, `src/cmd/comment.rs`, `src/cmd/search.rs`, `src/cmd/views.rs`, `src/cmd/config.rs`, `tests/cli_edit.rs`.
The human-only restriction on well-known config keys is T-0066.

## Handoff
Done in merge d5f57c5 (engine and M1 CLI): 276 workspace tests pass; demo/m1.sh runs end to end in dir mode, and branch mode works through matyan-git.
