---
id: T-0029
title: Manifest, discovery and data locations
status: done
milestone: M1
depends_on: [T-0017]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Find and read a project's `.matyan.toml` (format.md section 2, D10) and work out where its git dir, data dir, lock dir, state dir and views live (the local-state section of `docs/spec/runtime.md`), as pure functions of their inputs.

## Acceptance criteria
- [x] `manifest.rs`: parse and validate `.matyan.toml` per section 2 (types, patterns, a `matyan` version above 1 refused); unknown keys kept; render a manifest for `matyan init`.
- [x] `location.rs`: parse `data` into `branch:<name>` (git branch-name rules; the subset accepted is documented), `repo:<url>#<path>` (the URL is everything before the last `#`; the path rules of section 2) and `dir:<path>`.
- [x] `discover.rs`: the discovery order of runtime.md (`MATYAN_MANIFEST` with no walk-up, otherwise a walk up from the directory to the first `.matyan.toml`, the way git finds `.git`); clear errors for "not found" and for an override that isn't a file.
- [x] `paths.rs`: from the manifest directory, the git common dir (for `branch:`, passed in by the caller; the store never runs git) and `MATYAN_HOME`, compute the git dir, data dir, lock dir, state dir and views dir of each mode exactly as runtime.md's local-state table says, including `<h>` for repo mode.
- [x] `crates/matyan-store/tests/manifest.rs`: valid and invalid values of each key; unknown keys survive parse and render; discovery from a nested directory and from a second git worktree's directory; the override; each location form, including a URL that contains `#`; path traversal rejected; the paths of each mode, including Windows-style paths.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** store-a. **Owns:** `crates/matyan-store/src/manifest.rs`, `src/location.rs`, `src/discover.rs`, `src/paths.rs`, `tests/manifest.rs`.
**Dependencies:** `toml`, `sha2`.
**Read:** format.md 2; `docs/spec/runtime.md` (local state, discovery); D10.

## Handoff
Done in merge 38a85d3 (matyan-store, 62 tests): manifest and discovery, five-part locations per runtime.md section 2, replica ID, config, trust, locks with owner records and timeouts, change-file scan, validation and atomic writes.
