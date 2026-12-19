---
id: T-0054
title: Git push, unpushed status and bare data-repo clone
status: done
milestone: M3
depends_on: [T-0033, T-0052]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The rest of `matyan-git` for sync: a push whose result tells a retryable rejection from a real failure, the counts behind `matyan status`, the choice of remote, and the bare clone of a separate data repo for `repo:` mode.

## Acceptance criteria
- [x] `push.rs`: the S5 push of `docs/spec/runtime.md` (`--porcelain --no-verify --no-signed`, full destination ref name), with the result parsed from the porcelain line: success (then update the tracking ref), rejected as fetch-first or non-fast-forward (retryable), remote rejected with its reason (not retryable), and other failures classified like fetch.
- [x] `status.rs`: unpushed op-path additions with `diff-tree --diff-filter=A` against the tracking ref, both refs read with one `for-each-ref`, per runtime.md's status section.
- [x] `remote.rs`: remote and branch resolution of runtime.md (branch mode: `branch.<b>.remote`, `origin`, the only remote, or none with a warning when there are several; repo mode: `origin` and the bare clone's `HEAD` branch).
- [x] `clone.rs`: `git clone --bare` into `git.tmp-<random>` and rename to `git`, so an interrupted clone never leaves a half clone at the final path.
- [x] `crates/matyan-git/tests/push.rs`: push to a bare repo; two clones pushing at once, one rejected as non-fast-forward; a server-side `pre-receive` hook that refuses gives "remote rejected"; an SSH remote whose `GIT_SSH_COMMAND` fails is classified; unpushed counts before and after a push; an interrupted clone is retried.
- [x] `scripts/check.sh` passes on all three OSes.

## Notes
**Lane:** git-b. **Owns:** `crates/matyan-git/src/push.rs`, `src/status.rs`, `src/remote.rs`, `src/clone.rs`, `tests/push.rs`.
Depends technically only on T-0033 (see `docs/plan.md` on pulling it forward).

## Handoff
Done in merge 39e0d91 (sync): Engine::sync per runtime.md 10 for branch and repo mode, status, sync before claim, doctor git checks; 32 tests with local bare remotes (three machines syncing concurrently); demo/m3.sh. CI green on Linux, macOS and Windows.
