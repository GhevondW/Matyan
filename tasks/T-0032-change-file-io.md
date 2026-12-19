---
id: T-0032
title: Change file scanning, reading and writing
status: done
milestone: M1
depends_on: [T-0021, T-0030]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The store's view of `ops/`: stat and list the month directories cheaply, read and validate candidates, and write new change files atomically at their canonical path (format.md sections 3, 4.3 and 10). The engine's refresh (T-0037) builds the fast path of `docs/spec/runtime.md` on these calls.

## Acceptance criteria
- [x] `changes.rs`: `stat_dirs(project_dir)` returns `ops/` and each `ops/<YYYY-MM>/` with its mtime; `list_dir` returns change-file names, dotfiles and anything else under `ops/` (a directory at the wrong depth, a file with a bad name), the last reported as invalid; `read(project_dir, rel_path)` returns the bytes and a `ValidChange` or the `Invalid` reason; `stat_file` returns size and mtime for the stat sweep of sync.
- [x] `write_change(project_dir, draft)` creates the month directory if needed (fsyncing `ops/`) and writes the draft's canonical bytes at its path with the atomic write of T-0030.
- [x] `remove_stale_temp(dir)` deletes `.*.tmp` files; the caller holds `write.lock`.
- [x] `crates/matyan-store/tests/changes.rs`: write then list; a leftover temp file is listed as a dotfile and removed; an invalid file is reported with its reason; a file in the wrong month directory; modified bytes; a new month directory changes the mtime of `ops/`; an `#[ignore]` test lists 10,000 files (time in the Handoff).
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** store-b. **Owns:** `crates/matyan-store/src/changes.rs`, `tests/changes.rs`.
**Read:** format.md 3, 4.3, 10; `docs/spec/runtime.md` (write path, read path).

## Handoff
Done in merge 38a85d3 (matyan-store, 62 tests): manifest and discovery, five-part locations per runtime.md section 2, replica ID, config, trust, locks with owner records and timeouts, change-file scan, validation and atomic writes.
