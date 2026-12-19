//! Matyan's git layer: a thin, typed wrapper around the `git` command line. It creates the
//! data branch with plumbing (no worktree), clones data repos, and provides the steps of a
//! sync (commit, fetch, inspect incoming, merge, push) as separate functions. Network
//! operations always shell out to `git`, so the user's SSH keys and credential helpers just
//! work.
//!
//! Spec: `docs/spec/runtime.md` sections 9–12 and 16–17; the validity gate is format.md
//! section 10. This crate does no locking, no validation of file bytes and no writing into
//! the data dir: the engine (`matyan-engine`) assembles the sync from these steps, holds
//! `sync.lock` and `write.lock`, validates blobs and materializes files.
//!
//! # Running git (runtime.md section 9.2)
//!
//! - [`Git::new`] takes the executable (the engine passes `MATYAN_GIT`, else `git`), checks
//!   `git --version` ≥ 2.31 ([`GitError::TooOld`]) and learns `rev-parse --local-env-vars`.
//! - [`Repo::open`] addresses one repository by its git dir. Every command is `git
//!   --git-dir=<git dir> -c core.hooksPath=<empty dir> -c core.autocrlf=false -c
//!   core.eol=lf -c core.safecrlf=false -c commit.gpgSign=false -c color.ui=false ...`
//!   (plus `core.longpaths=true` on Windows), with the repository-local variables unset,
//!   `LC_ALL=C`, stdin from the null device, `GIT_INDEX_FILE` only for the scratch index,
//!   a per-command timeout, and git's stderr kept in every error.
//! - [`RepoOptions::interactive`] `= false` is the non-interactive mode
//!   (`GIT_TERMINAL_PROMPT=0`, `GCM_INTERACTIVE=never`, ssh `BatchMode=yes` unless the user
//!   configured ssh). In that mode each git child also runs in its own process group on
//!   Unix, and a timeout sends `SIGTERM`, then `SIGKILL` after 2 s, to the whole group.
//!   In interactive mode the child stays in the terminal's process group so that git and
//!   ssh can prompt, and a timeout kills git only. On Windows a timeout kills git only.
//! - Object IDs are 40 or 64 hex ([`ObjectId`]); the empty tree comes from `git mktree`
//!   ([`Repo::empty_tree`]); fetches go by ref name only.
//!
//! # The sync of runtime.md section 10, step by step
//!
//! `b` is the data branch, `r` the remote, `X` the scratch index `<lock dir>/data.index`.
//!
//! | Step | Calls |
//! |---|---|
//! | S0 | [`Git::new`] (once per process); [`Repo::choose_remote`] (branch mode) or `origin` and [`Repo::head_branch`] (repo mode); [`Repo::worktrees_on_branch`] must be empty; [`Repo::remove_stale_ref_locks`] |
//! | S2 P-reconcile | [`Repo::resolve_ref`]`(refs/heads/b)`; if it differs from `materialized`: [`Repo::changes`]`(materialized, tip)`, which must be [`Changes::is_clean`]; [`Repo::blobs`] for its additions; validate and write each file; write `materialized` |
//! | S2 P-commit | [`Repo::scratch_index`] → [`ScratchIndex::reset`] + [`ScratchIndex::paths`] for `tracked` (or [`Repo::list_tree`]); validate the pending files; [`Repo::hash_files`]`(…, true)`; [`Repo::commit_records`] with [`IndexRecord::file`] per file; on [`CommitOutcome::RefMoved`] start over (≤ 3 times) |
//! | S3 | [`Repo::fetch_branch`] → [`FetchOutcome::Fetched`] (`R`, `R_old`, `rewritten`) or [`FetchOutcome::NoRemoteBranch`]; errors: [`GitError::remote_failure`] gives `auth` / `offline` / `error`, [`GitError::stderr_tail`] the report's `git_stderr` |
//! | S4 P-gate | [`Repo::inspect_incoming`]`(H, R)` → [`Incoming`]: [`Relation`], every merge base, [`Changes`] with `additions` (op paths, regular modes), `rejected` (with [`RejectReason`]) and `non_op`; validate every addition's bytes from [`Repo::blobs`] with its path ([`split_op_path`] gives the project-relative path) |
//! | S4 P-merge | [`Repo::merge_incoming`] → [`MergeOutcome`] (up to date, fast-forward, union merge commit with parents `H` and `R`, or `RefMoved`); then P-reconcile as in S2 |
//! | S5 | [`Repo::push_branch`] → [`PushOutcome::Pushed`] (the tracking ref is updated), [`PushOutcome::Behind`] (back to S3 with backoff), [`PushOutcome::Refused`] (no retry), or an error to classify; [`Repo::op_additions`]`(R, H2)` counts `pushed` |
//!
//! Status (section 11): [`Repo::branch_status`] (or [`Repo::read_refs`],
//! [`Repo::ahead_behind`] and [`Repo::op_additions`] separately).
//!
//! First connection (section 12): branch mode uses [`Git::show_toplevel`],
//! [`Git::common_dir`] and [`Repo::ensure_data_branch`]; repo mode uses
//! [`Git::clone_bare`], [`Repo::head_branch`], [`Repo::fetch_branch`] once, and, when the
//! branch lacks the project dir, [`Repo::hash_bytes`]`(`[`ATTRIBUTES_CONTENT`]`)` plus
//! [`Repo::commit_records`] (with `parent: None` for an empty remote). `doctor` can use
//! [`Repo::compare_with_dir`] and [`Repo::list_tree`].

mod branch;
mod diff;
mod error;
mod exec;
mod git;
mod index;
mod log;
mod objects;
mod oid;
mod paths;
mod remote;
mod repo;
mod status;
mod version;

pub use branch::{BranchSource, DataBranch};
pub use diff::{
    Addition, Changes, DiffStatus, Incoming, RawEntry, RejectReason, Rejection, Relation, mode,
    parse_raw_diff,
};
pub use error::{GitError, RemoteFailure, classify_remote_stderr, tail_lines};
pub use exec::Output;
pub use git::{DEFAULT_LOCAL_TIMEOUT, DEFAULT_NETWORK_TIMEOUT, Git, GitBuilder};
pub use index::{
    CommitOutcome, CommitRequest, IndexRecord, MergeOutcome, MergeRequest, ScratchIndex,
};
pub use log::{LogRevs, TrailerCommit, parse_trailer_log};
pub use objects::{Blob, Blobs, DirMismatch, ObjectKind, TreeEntry};
pub use oid::{ObjectFormat, ObjectId};
pub use paths::{
    ATTRIBUTES_CONTENT, ATTRIBUTES_FILE, OPS_SEGMENT, is_dot_file, is_op_path, split_op_path,
};
pub use remote::{FetchOutcome, PushKind, PushOutcome, RemoteChoice};
pub use repo::{GitCommand, RefUpdate, Repo, RepoOptions, branch_ref, tracking_ref};
pub use status::BranchStatus;
pub use version::GitVersion;
