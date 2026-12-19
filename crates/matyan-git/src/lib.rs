//! A thin wrapper around the `git` command line: the orphan data branch, its hidden worktree,
//! the data-repo clone, and the sync steps (commit, fetch, inspect incoming, merge, push).
//! Network operations always shell out to `git`, so the user's SSH keys and credential
//! helpers just work.
//!
//! Spec: `docs/spec/runtime.md` (sync section).
