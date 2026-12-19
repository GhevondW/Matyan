---
id: T-0030
title: Atomic file writes, locks and the replica ID
status: in_progress
milestone: M1
depends_on: [T-0017]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Crash-safe file writes (brief section 6), the locks that coordinate processes on one machine (D3), and the replica ID that each state dir owns (D6), all as `docs/spec/runtime.md` specifies them.

## Acceptance criteria
- [ ] `atomic.rs`: the atomic write of runtime.md's write path (create-new `.<name>.tmp` in the target directory, `sync_all`, identical existing file counts as success, rename, directory fsync on Unix and write-through rename on Windows); `replace(path, bytes)` for small files that get rewritten (`replica.json`, `trusted.toml`, `.generated.json`); listing helpers that report names starting with `.` separately.
- [ ] `lock.rs`: `write.lock`, `sync.lock` and `views.lock` with `std::fs::File::lock` and `try_lock`, polled with the backoff of runtime.md; the `<lock>.owner` holder record written on acquire and truncated on release; a timeout error naming the holder (for `E_LOCKED`); a lock file is never deleted or written.
- [ ] `statedir.rs`: create the state dir; `replica.json` exactly as runtime.md's replica-ID section says (10 characters of OS randomness, the canonical absolute state-dir path, a new ID when the file is missing or the path differs); a `rotate()` call the engine uses after a duplicate-replica finding; `last_fetch` read and written in the lock dir.
- [ ] `crates/matyan-store/tests/atomic_lock.rs`: a crash simulated before the rename leaves only a dotfile; a stale temp file is replaced; parallel writers in threads; lock exclusion between processes (the test runs its own executable again as a child that holds the lock); the lock is free once the child is killed; the owner record names the holder; a copied state dir gets a new replica ID, and a symlinked path to the same dir does not.
- [ ] `scripts/check.sh` passes on all three OSes.

## Notes
**Lane:** store-b. **Owns:** `crates/matyan-store/src/atomic.rs`, `src/lock.rs`, `src/statedir.rs`, `tests/atomic_lock.rs`.
**Dependencies:** `getrandom`, `serde_json`; dev `tempfile`.
**Read:** `docs/spec/runtime.md` (replica ID, write path, locks, crash safety); D3, D6.

## Handoff
In progress: matyan-store agent.
