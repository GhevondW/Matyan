//! Sync (runtime.md section 10, D20): commit the pending changes, fetch, judge the incoming data
//! with the validity gate (format.md section 10, D9), merge, materialize and ingest, push with
//! retries. The engine's API is [`Engine::sync`]; its result is a [`SyncReport`], which the CLI
//! (`matyan sync`), the MCP `sync` tool and the TUI render.
//!
//! | Step | Where | Locks |
//! |---|---|---|
//! | S0 | `sync.lock`; refuse a checked-out data branch; stale ref locks; repo mode's default branch | `sync.lock` (+ `write.lock` for the cleanup) |
//! | S1 | the per-operation flow ingests hand-edited views | `views.lock` |
//! | S2 | stat sweep of committed files, refresh, P-commit | `write.lock` |
//! | S3 | `git fetch` by ref name, `last_fetch` | none |
//! | S4 | P-gate (every merge base, every added blob validated), P-merge, P-reconcile, ingest, duplicate-replica check | `write.lock` |
//! | S5 | `git push --porcelain`, retried with backoff on "fetch first" / "non-fast-forward" | none |
//! | S6 | views, release `sync.lock`, the report | `views.lock` |
//!
//! In repo mode a sync covers every project of the data repo: P-commit commits the pending
//! files of every project directory, P-reconcile writes every project's incoming files, and
//! the indexes of the other projects that this machine has opened are updated too.
//!
//! Failures keep what was done: a failed fetch or push leaves the local commit, and a refused
//! merge leaves local data untouched. They are returned as `E_SYNC` or `E_REMOTE_INVALID`
//! errors that carry the report ([`Error::sync`]).

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use matyan_core::{ChangeId, TicketId};
use matyan_git::{
    Changes, CommitOutcome, CommitRequest, FetchOutcome, GitError, IndexRecord, MergeOutcome,
    MergeRequest, ObjectId, PushKind, PushOutcome, RefUpdate, Relation, split_op_path,
    tracking_ref,
};
use matyan_index::{ClaimFilter, Index, IngestItem, ListQuery};
use matyan_store::changes::check_change_bytes;
use matyan_store::{DataLocation, Lock, fsutil};
use serde::{Deserialize, Serialize};

use crate::compact::View;
use crate::dto::ConflictDto;
use crate::error::{BadFile, Error, ErrorCode, Result};
use crate::gitmode::{
    GitBackend, UNSAFE_DIR_DETAIL, git_error, read_materialized, safe_project_dir, tree_prefix_of,
    write_materialized,
};
use crate::open::Engine;
use crate::read::ConflictFilter;

/// Ten minutes: incoming changes further ahead than this raise `clock_skew`.
const SKEW_MS: u64 = 10 * 60 * 1000;
/// A ref lock older than this was left by a killed git (runtime.md section 16).
const STALE_REF_LOCK: Duration = Duration::from_secs(60);
/// P-commit's compare-and-set retries (runtime.md section 9.4, step 10).
const COMMIT_ATTEMPTS: usize = 3;
/// Non-op paths listed in the `ignored_paths` warning.
const IGNORED_SHOWN: usize = 20;
/// `sync_stale`: a fetch older than this.
pub const STALE_AFTER_MS: u64 = 24 * 60 * 60 * 1000;

/// How to sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncOptions {
    /// `false` commits, fetches and merges, but doesn't push (stops after S4).
    pub push: bool,
    /// Test-only: stop as if the process died at this point (locks are released, nothing
    /// else is cleaned up), to check that the next sync completes the work.
    #[doc(hidden)]
    pub crash_at: Option<CrashPoint>,
}

impl Default for SyncOptions {
    fn default() -> Self {
        SyncOptions {
            push: true,
            crash_at: None,
        }
    }
}

/// Where [`SyncOptions::crash_at`] stops a sync (runtime.md section 16).
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashPoint {
    /// P-commit moved the branch, before `materialized` and the `committed` flags.
    AfterCommitRef,
    /// After S2, before the fetch.
    AfterCommit,
    /// P-merge moved the branch, before P-reconcile wrote the incoming files.
    AfterMergeRef,
    /// After S4, before the push.
    BeforePush,
}

/// The outcome of a sync (runtime.md section 10's `status`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncStatus {
    /// Everything that was asked was done.
    #[default]
    Ok,
    /// No remote: committed only.
    CommittedOnly,
    /// The remote could not be reached.
    Offline,
    /// Credentials are missing or wrong.
    Auth,
    /// The incoming data failed the validity gate; nothing was merged.
    Rejected,
    /// The push was rejected as behind more than `push_retries` times.
    PushFailed,
    /// The remote refused the push (a hook, a protected branch).
    PushRefused,
    /// Any other failure.
    Error,
}

impl SyncStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            SyncStatus::Ok => "ok",
            SyncStatus::CommittedOnly => "committed_only",
            SyncStatus::Offline => "offline",
            SyncStatus::Auth => "auth",
            SyncStatus::Rejected => "rejected",
            SyncStatus::PushFailed => "push_failed",
            SyncStatus::PushRefused => "push_refused",
            SyncStatus::Error => "error",
        }
    }

    /// Whether the sync failed (an `E_SYNC` or `E_REMOTE_INVALID` error).
    pub fn is_failure(&self) -> bool {
        !matches!(self, SyncStatus::Ok | SyncStatus::CommittedOnly)
    }
}

/// A local actor's claim that a sync overturned (runtime.md section 14).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClaimLost {
    pub ticket: String,
    /// The local actor that held it.
    pub actor: String,
    /// Who holds it now; `None` when it was released or ran out.
    pub winner: Option<String>,
}

/// One path the gate refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RejectedPath {
    /// The tree path in the data branch.
    pub path: String,
    /// `modified`, `deleted`, `type changed`, `symlink`, `submodule`, or a validation code
    /// such as `not_canonical`, `id_mismatch`, `bad_path`, `unsupported_version`.
    pub reason: String,
    /// More about the reason; `""` when there is nothing more (always present in JSON,
    /// cli.md 5.1).
    #[serde(default)]
    pub detail: String,
}

/// A warning of the sync report: `remote_rewritten`, `clock_skew`, `ignored_paths`,
/// `duplicate_replica`, `pending_during_sync`, `remote_ambiguous`, `skipped_invalid`,
/// `default_branch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SyncWarning {
    pub kind: String,
    pub message: String,
    /// The paths it is about; `[]` when none (always present in JSON, cli.md 5.1).
    pub paths: Vec<String>,
}

/// The sync report (runtime.md section 10; cli.md section 5 "Sync"; mcp.md section 5.12).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SyncReport {
    pub status: SyncStatus,
    /// `branch`, `repo` or `dir` (dir mode has no sync).
    pub mode: String,
    /// Change files committed by P-commit (every project of the data repo).
    pub committed: usize,
    /// Change files received and materialized.
    pub received: usize,
    /// Change files the remote lacked before the push: op-path additions from `R` to `H2`.
    pub pushed: usize,
    /// Tickets of this project touched by received changes.
    pub received_tickets: Vec<String>,
    /// Conflicts first found during this sync, unresolved.
    pub new_conflicts: Vec<ConflictDto>,
    /// Local actors whose claims were overturned.
    pub claims_lost: Vec<ClaimLost>,
    /// The gate's refusals.
    pub rejected: Vec<RejectedPath>,
    pub warnings: Vec<SyncWarning>,
    /// Fetch attempts (1 plus the push retries).
    pub attempts: u32,
    pub remote: Option<String>,
    pub branch: Option<String>,
    /// The last successful fetch, RFC 3339.
    pub last_fetch: Option<String>,
    /// The last 5 lines of git's stderr on failure.
    pub git_stderr: Option<String>,
    /// The commit P-commit made, if any.
    pub commit: Option<String>,
    /// The branch tip after the sync.
    pub head: Option<String>,
    /// How the push went: `created`, `fast_forward`, `up_to_date`; `None` when nothing was
    /// pushed (no remote, `push: false`, already up to date, or a failure).
    pub push: Option<String>,
    /// Whether the push step was asked for.
    pub push_requested: bool,
}

impl SyncReport {
    fn warn(&mut self, kind: &str, message: impl Into<String>, paths: Vec<String>) {
        self.warnings.push(SyncWarning {
            kind: kind.into(),
            message: message.into(),
            paths,
        });
    }

    /// What happened, as in `synced: <what happened>` (mcp.md 5.12).
    pub fn summary(&self) -> String {
        let mut first = Vec::new();
        if self.committed > 0 {
            first.push(format!("committed {}", plural(self.committed, "change")));
        }
        if self.push.is_some() && self.pushed > 0 {
            if self.committed > 0 {
                first.push("pushed".to_string());
            } else {
                first.push(format!("pushed {}", plural(self.pushed, "change")));
            }
        }
        let mut parts = Vec::new();
        if !first.is_empty() {
            parts.push(first.join(", "));
        }
        if self.received > 0 {
            parts.push(format!(
                "received {} on {}",
                plural(self.received, "change"),
                plural(self.received_tickets.len(), "ticket")
            ));
        }
        if parts.is_empty() {
            parts.push("nothing to commit; up to date".into());
        }
        if !self.push_requested && self.remote.is_some() {
            parts.push("not pushed (push: false)".into());
        }
        parts.join("; ")
    }

    /// The compact text of the MCP `sync` tool and `matyan sync --compact` (mcp.md 5.12).
    pub fn compact_text(&self, view: &View) -> String {
        if self.mode == "dir" {
            return "sync: not available for dir: data; nothing to do".into();
        }
        let mut lines = Vec::new();
        if self.status == SyncStatus::CommittedOnly {
            lines.push(format!(
                "committed {}; no remote configured, so nothing was fetched or pushed",
                plural(self.committed, "change")
            ));
        } else {
            lines.push(format!("synced: {}", self.summary()));
        }
        lines.extend(self.conflict_lines(view, 5));
        lines.join("\n")
    }

    /// `new conflicts <n>:`, up to `max` C-lines, and `+<n> more ...`.
    fn conflict_lines(&self, view: &View, max: usize) -> Vec<String> {
        let mut lines = Vec::new();
        if self.new_conflicts.is_empty() {
            return lines;
        }
        lines.push(format!("new conflicts {}:", self.new_conflicts.len()));
        for c in self.new_conflicts.iter().take(max) {
            lines.push(crate::compact::c_line(view, c, false));
        }
        if self.new_conflicts.len() > max {
            lines.push(format!(
                "+{} more (get {} or ask the human to open the inbox)",
                self.new_conflicts.len() - max,
                self.new_conflicts[max].id
            ));
        }
        lines
    }

    /// The human text of `matyan sync` (cli.md 6.18).
    pub fn human_text(&self) -> String {
        if self.mode == "dir" {
            return "sync: not available for dir: data\n".into();
        }
        let mut s = String::new();
        if self.status == SyncStatus::CommittedOnly {
            s.push_str(&format!(
                "committed {}; no remote configured, so nothing was fetched or pushed\n",
                plural(self.committed, "change")
            ));
            self.push_warnings(&mut s);
            return s;
        }
        let from = format!(
            "{}/{}",
            self.remote.as_deref().unwrap_or("origin"),
            self.branch.as_deref().unwrap_or("")
        );
        if self.committed > 0 {
            let short = self
                .commit
                .as_deref()
                .map(|c| format!(" ({})", &c[..7.min(c.len())]))
                .unwrap_or_default();
            s.push_str(&format!(
                "committed {}{short}\n",
                plural(self.committed, "change")
            ));
        }
        if self.received > 0 {
            s.push_str(&format!(
                "received {} on {} from {from}\n",
                plural(self.received, "change"),
                plural(self.received_tickets.len(), "ticket")
            ));
        }
        match self.push.as_deref() {
            Some(_) if self.pushed > 0 && self.pushed == self.committed => s.push_str("pushed\n"),
            Some(_) if self.pushed > 0 => s.push_str(&format!(
                "pushed {} to {from}\n",
                plural(self.pushed, "change")
            )),
            Some("created") => s.push_str(&format!("pushed (created {from})\n")),
            _ if !self.push_requested => s.push_str("not pushed (--no-push)\n"),
            _ => {}
        }
        if s.is_empty() {
            s.push_str("nothing to commit; up to date\n");
        }
        for c in &self.claims_lost {
            s.push_str(&format!(
                "claim lost: {} held by {}; {}\n",
                c.ticket,
                c.actor,
                match &c.winner {
                    Some(w) => format!("{w} holds it now"),
                    None => "it is no longer held".into(),
                }
            ));
        }
        if !self.new_conflicts.is_empty() {
            s.push_str(&format!("new conflicts ({}):\n", self.new_conflicts.len()));
            for c in &self.new_conflicts {
                s.push_str(&format!("  {}\n", c.human_line()));
            }
            s.push_str("Review: matyan inbox, or matyan ui --conflicts\n");
        }
        self.push_warnings(&mut s);
        s
    }

    /// `warning: <message>` lines, each with its paths.
    fn push_warnings(&self, s: &mut String) {
        for w in &self.warnings {
            s.push_str(&format!("warning: {}\n", w.message));
            for p in &w.paths {
                s.push_str(&format!("  {p}\n"));
            }
        }
    }
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

// ----- last_fetch ----------------------------------------------------------------------------

/// Why the last fetch failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchError {
    /// `offline`, `auth` or `error`.
    pub kind: String,
    /// The last line of git's error.
    pub message: String,
}

/// The last fetch whose data the gate refused (for the `sync_refused` notice and doctor's
/// `incoming` check). Cleared by the next successful merge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefusedFetch {
    /// The remote commit `R`.
    pub commit: String,
    pub remote: String,
    pub branch: String,
    /// When, RFC 3339.
    pub at: String,
    pub files: Vec<RejectedPath>,
}

/// `<lock dir>/last_fetch` (runtime.md section 11).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastFetch {
    /// The last successful fetch, RFC 3339.
    pub ok_at: Option<String>,
    /// The last attempt, RFC 3339.
    pub attempt_at: Option<String>,
    /// The last attempt's failure; `None` when it succeeded.
    pub error: Option<FetchError>,
    /// The last refused incoming data, if not merged since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<RefusedFetch>,
}

impl LastFetch {
    /// Reads the file; a missing or unreadable one is empty.
    pub fn load(path: &Path) -> LastFetch {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn save(&self, path: &Path) -> Result<()> {
        let bytes = serde_json::to_vec(self).map_err(|e| Error::internal(e.to_string()))?;
        fsutil::write_atomic(path, &bytes)?;
        Ok(())
    }

    /// `ok_at` in milliseconds since the Unix epoch.
    pub fn ok_ms(&self) -> Option<u64> {
        parse_utc(self.ok_at.as_deref()?)
    }
}

/// Milliseconds of an RFC 3339 UTC time as [`fsutil::format_utc`] writes it.
pub(crate) fn parse_utc(s: &str) -> Option<u64> {
    format!("{s}/0")
        .parse::<matyan_core::Hlc>()
        .ok()
        .map(|h| h.wall_ms)
}

// ----- the procedure ---------------------------------------------------------------------------

/// The change ID in a change file's name (`<stamp>-<counter>-<id>.json`).
pub(crate) fn change_id_of_path(path: &str) -> Option<ChangeId> {
    let name = path.rsplit('/').next()?;
    let stem = name.strip_suffix(".json")?;
    let id = stem.rsplit('-').next()?;
    ChangeId::parse(id).ok()
}

fn mtime_ns_of(path: &Path) -> Option<i64> {
    std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
}

/// An op file found in the data dir.
struct DataFile {
    /// The tree path (relative to the data dir, `/`).
    tree_path: String,
    abs: PathBuf,
    regular: bool,
}

/// Every file at an op path in the data dir whose path has no segment starting with `.`
/// (P-commit step 4). Readers ignore dot segments, and the gate refuses them, so they are never
/// committed.
fn data_op_files(data_dir: &Path) -> Result<Vec<DataFile>> {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<DataFile>) -> Result<()> {
        let rd = match std::fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(crate::error::io_error("list", dir, e)),
        };
        for entry in rd {
            let entry = entry.map_err(|e| crate::error::io_error("list", dir, e))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let child = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let ft = entry
                .file_type()
                .map_err(|e| crate::error::io_error("stat", &path, e))?;
            if ft.is_dir() {
                walk(&path, &child, out)?;
            } else if matyan_git::is_op_path(&child) {
                out.push(DataFile {
                    tree_path: child,
                    abs: path,
                    regular: ft.is_file(),
                });
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(data_dir, "", &mut out)?;
    out.sort_by(|a, b| a.tree_path.cmp(&b.tree_path));
    Ok(out)
}

/// An index of another project of the same data repo on this machine (repo mode).
struct OtherIndex {
    index: Index,
    /// Its tree prefix.
    prefix: String,
}

impl Engine {
    /// Syncs (runtime.md section 10): commit, fetch, gate, merge, push. Dir mode runs the
    /// view ingestion and a refresh only, and reports `mode: "dir"`.
    ///
    /// Errors: `E_UNTRUSTED`; `E_INVALID_DATA` (local data, including a pending change file
    /// of this project that fails validation); `E_LOCKED`; `E_SYNC` (network, authentication,
    /// a refused or repeatedly rejected push, a checked-out data branch) and `E_REMOTE_INVALID`
    /// (the gate refused the incoming data; nothing merged), both with the report in
    /// [`Error::sync`].
    pub fn sync(&mut self, opts: &SyncOptions) -> Result<SyncReport> {
        self.sync_with_progress(opts, &|_| {})
    }

    /// [`Engine::sync`], telling `progress` each step as it starts: `commit`, `fetch`,
    /// `merge`, `push`, and `push (try <n>/<max>)` when a rejected push is retried (ui.md
    /// section 8).
    pub fn sync_with_progress(
        &mut self,
        opts: &SyncOptions,
        progress: &dyn Fn(&str),
    ) -> Result<SyncReport> {
        // Sync is a write tool in every mode, dir mode included (mcp.md section 3.2).
        self.require_trusted()?;
        if self.git.is_none() {
            return self.op(|e| {
                Ok(SyncReport {
                    mode: e.locs.data.kind().to_string(),
                    push_requested: opts.push,
                    ..SyncReport::default()
                })
            });
        }
        let lock = self.acquire_sync_lock()?;
        let out = self.op(|e| e.sync_run(opts, progress));
        drop(lock);
        out
    }

    /// `sync.lock`: one sync at a time per data dir. The wait is bounded by the longest a sync
    /// can take with every git command timing out.
    fn acquire_sync_lock(&mut self) -> Result<Lock> {
        let mut options = self.lock_options();
        let s = &self.settings;
        options.timeout = s.lock_timeout + s.sync_timeout * 2 * (s.push_retries + 1);
        let path = self.locs.sync_lock_path();
        Ok(match self.lock_wait.as_mut() {
            Some(cb) => Lock::acquire_with_progress(&path, &options, &mut |w| cb(w))?,
            None => Lock::acquire(&path, &options)?,
        })
    }

    fn backend(&self) -> &GitBackend {
        self.git.as_ref().expect("git mode")
    }

    fn sync_run(&mut self, opts: &SyncOptions, progress: &dyn Fn(&str)) -> Result<SyncReport> {
        let start_seq = self.index.version()?.seq;
        let g = self.backend();
        let mut report = SyncReport {
            mode: self.locs.data.kind().to_string(),
            remote: g.remote.clone(),
            branch: Some(g.branch.clone()),
            push_requested: opts.push,
            ..SyncReport::default()
        };
        let held = self.local_claims()?;
        let outcome = self.sync_steps(opts, &mut report, progress);
        if !matches!(&outcome, Err(e) if e.code == ErrorCode::Internal && e.message.starts_with("simulated crash"))
        {
            self.finish_report(&mut report, start_seq, &held);
        }
        match outcome {
            Ok(()) => Ok(report),
            Err(mut e) => {
                if matches!(e.code, ErrorCode::Sync | ErrorCode::RemoteInvalid) {
                    // A failure that set no status of its own (the branch moved during the
                    // merge) is `error`, never `ok` (runtime.md section 10).
                    if !report.status.is_failure() {
                        report.status = SyncStatus::Error;
                    }
                    e.sync = Some(Box::new(report));
                }
                Err(e)
            }
        }
    }

    fn sync_steps(
        &mut self,
        opts: &SyncOptions,
        report: &mut SyncReport,
        progress: &dyn Fn(&str),
    ) -> Result<()> {
        self.sync_s0(report)?;
        progress("commit");
        self.with_write_lock(|e| e.sync_s2(opts, report))?;
        crash(opts, CrashPoint::AfterCommit)?;
        let Some(remote) = self.remote().map(str::to_string) else {
            report.status = SyncStatus::CommittedOnly;
            report.head = self.backend().tip()?.map(|t| t.to_string());
            return Ok(());
        };
        let branch = self.backend().branch.clone();
        let retries = self.settings.push_retries;
        loop {
            report.attempts += 1;
            // S3: fetch, without locks.
            progress("fetch");
            let r = self.sync_fetch(&remote, &branch, report)?;
            // S4: gate and merge.
            if let Some(r) = &r {
                progress("merge");
                self.with_write_lock(|e| e.sync_merge(r, &remote, opts, report))?;
            }
            let h2 = self.backend().tip()?;
            report.head = h2.as_ref().map(ToString::to_string);
            crash(opts, CrashPoint::BeforePush)?;
            if !opts.push {
                return Ok(());
            }
            let Some(h2) = h2 else {
                return Ok(());
            };
            if r.as_ref() == Some(&h2) {
                return Ok(());
            }
            // S5: push, without locks.
            if report.attempts == 1 {
                progress("push");
            } else {
                progress(&format!("push (try {}/{})", report.attempts, retries + 1));
            }
            let repo = self.backend().repo();
            match repo.push_branch(&remote, &h2, &branch) {
                Ok(PushOutcome::Pushed {
                    kind,
                    tracking_updated,
                }) => {
                    report.pushed = repo.op_additions(r.as_ref(), &h2).map_err(git_error)?.len();
                    report.push = Some(
                        match kind {
                            PushKind::Created => "created",
                            PushKind::FastForward => "fast_forward",
                            PushKind::UpToDate => "up_to_date",
                        }
                        .into(),
                    );
                    if !tracking_updated {
                        report.warn(
                            "tracking_ref",
                            format!(
                                "pushed, but {} could not be updated; the next fetch fixes it",
                                tracking_ref(&remote, &branch)
                            ),
                            Vec::new(),
                        );
                    }
                    return Ok(());
                }
                Ok(PushOutcome::Behind { reason, stderr }) => {
                    if report.attempts > retries {
                        report.status = SyncStatus::PushFailed;
                        report.git_stderr = Some(matyan_git::tail_lines(&stderr, 5));
                        return Err(Error::new(
                            ErrorCode::Sync,
                            format!(
                                "the remote kept changing; try again ({} attempts, last: {reason})",
                                report.attempts
                            ),
                        )
                        .with_hint("retry later; local changes are safe"));
                    }
                    let mut b = [0u8; 2];
                    (self.random)(&mut b);
                    let jitter = u64::from(u16::from_le_bytes(b)) % 201;
                    std::thread::sleep(Duration::from_millis(
                        200 * u64::from(report.attempts) + jitter,
                    ));
                }
                Ok(PushOutcome::Refused { reason, stderr }) => {
                    report.status = SyncStatus::PushRefused;
                    report.git_stderr = Some(matyan_git::tail_lines(&stderr, 5));
                    return Err(Error::new(
                        ErrorCode::Sync,
                        format!("the remote refused the push: {reason}"),
                    )
                    .with_hint(
                        "a server hook or a protected branch refused it; local changes are safe",
                    ));
                }
                Err(e) => return Err(remote_error(report, "push", &e)),
            }
        }
    }

    /// S0: refuse a checked-out data branch, clean stale ref locks, and in repo mode learn
    /// the remote's default branch when this clone has none yet.
    fn sync_s0(&mut self, report: &mut SyncReport) -> Result<()> {
        let g = self.backend();
        let repo = g.repo();
        if !g.is_repo_mode() {
            let w = repo.worktrees_on_branch(&g.branch).map_err(git_error)?;
            if let Some(p) = w.first() {
                report.status = SyncStatus::Error;
                return Err(Error::new(
                    ErrorCode::Sync,
                    format!(
                        "the data branch {} is checked out at {}; switch that worktree to another \
                         branch",
                        g.branch,
                        p.display()
                    ),
                )
                .with_hint("Matyan never moves a checked-out branch"));
            }
            if g.remote_ambiguous {
                report.warn(
                    "remote_ambiguous",
                    format!(
                        "several remotes and none is configured for {} or named origin; set \
                         branch.{}.remote to sync",
                        g.branch, g.branch
                    ),
                    Vec::new(),
                );
            }
        }
        let b = g.branch_ref();
        let t = g.remote.as_deref().map(|r| tracking_ref(r, &g.branch));
        let mut refs = vec![b.clone()];
        refs.extend(t.clone());
        let stale = self.with_write_lock(|e| {
            let repo = e.backend().repo();
            let names: Vec<&str> = refs.iter().map(String::as_str).collect();
            repo.remove_stale_ref_locks(&names, STALE_REF_LOCK)
                .map_err(git_error)
        })?;
        for p in stale {
            report.warn(
                "stale_ref_lock",
                format!("removed a stale git ref lock {}", p.display()),
                Vec::new(),
            );
        }
        // Repo mode, before any data: the remote's default branch may differ from the one the
        // clone of an empty remote guessed.
        let g = self.backend();
        if g.is_repo_mode() && g.tip()?.is_none() {
            let repo = g.repo();
            let tracked = match &t {
                Some(t) => repo.resolve_ref(t).map_err(git_error)?.is_some(),
                None => true,
            };
            if !tracked
                && let Ok(Some(def)) = repo.remote_default_branch("origin")
                && def != g.branch
            {
                let new_ref = matyan_git::branch_ref(&def);
                self.with_write_lock(|e| {
                    e.backend()
                        .repo()
                        .command(["symbolic-ref", "HEAD", &new_ref])
                        .run()
                        .map_err(git_error)?;
                    if let Some(g) = e.git.as_mut() {
                        g.branch = def.clone();
                    }
                    Ok(())
                })?;
                report.branch = Some(def.clone());
                report.warn(
                    "default_branch",
                    format!("the data repo's default branch is {def}; using it"),
                    Vec::new(),
                );
            }
        }
        Ok(())
    }

    /// S2 under `write.lock`: the stat sweep, a refresh, P-commit.
    fn sync_s2(&mut self, opts: &SyncOptions, report: &mut SyncReport) -> Result<()> {
        self.remove_index_lock();
        self.stat_sweep()?;
        self.refresh_locked()?;
        self.p_commit(opts, report)
    }

    /// `data.index.lock` left by a killed git: only Matyan uses `data.index`, and this runs
    /// under `write.lock` (runtime.md section 16).
    fn remove_index_lock(&self) {
        let mut name = self.locs.data_index_path().into_os_string();
        name.push(".lock");
        let _ = std::fs::remove_file(PathBuf::from(name));
    }

    /// S2.1: every committed file's size and mtime against the index. A changed file whose
    /// bytes still equal the index's copy only gets its mtime recorded; other bytes block the
    /// sync (R2), and `doctor --fix` restores the file from git.
    fn stat_sweep(&mut self) -> Result<()> {
        let mut bad = Vec::new();
        for f in self.index.change_files()? {
            if !f.committed {
                continue;
            }
            let path = fsutil::join_rel(&self.locs.project_dir, &f.path);
            let Ok(meta) = std::fs::metadata(&path) else {
                continue; // a missing file: the refresh reports it
            };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos() as i64);
            if meta.len() == f.size && mtime == f.mtime_ns {
                continue;
            }
            let bytes =
                std::fs::read(&path).map_err(|e| crate::error::io_error("read", &path, e))?;
            if self.index.change_bytes(&f.id)?.as_deref() == Some(bytes.as_slice()) {
                self.index.set_mtime_ns(&f.path, mtime)?;
            } else {
                bad.push(BadFile {
                    path: f.path.clone(),
                    reason: "modified".into(),
                    detail: "a committed change file was changed in the data dir; run `matyan \
                             doctor --fix` to restore it from git"
                        .into(),
                });
            }
        }
        if bad.is_empty() {
            Ok(())
        } else {
            self.block_known_files(&bad)?;
            Err(Error::invalid_data(bad))
        }
    }

    /// Blocks the project on bad files of this project that the index knows (changed in place),
    /// in `rejected` next to the rows already there, so every command fails with
    /// `E_INVALID_DATA` until they are repaired (runtime.md section 17; format.md section 10).
    /// A refresh skips the names it knows; such a row makes it read the file again.
    fn block_known_files(&mut self, bad: &[BadFile]) -> Result<()> {
        let mut rows = self.index.rejected()?;
        for b in bad {
            if !rows.iter().any(|r| r.path == b.path) {
                rows.push(crate::refresh::rejected_row(b));
            }
        }
        self.index.replace_rejected(&rows)?;
        self.blocked = bad.to_vec();
        Ok(())
    }

    /// P-commit (runtime.md section 9.4) under `write.lock`: commits every pending op file of
    /// the data dir (every project in repo mode) in one commit, after validating each. An
    /// invalid pending file of this project aborts with `E_INVALID_DATA`; one of another
    /// project is left out and reported. Then corrects the `committed` flags.
    fn p_commit(&mut self, opts: &SyncOptions, report: &mut SyncReport) -> Result<()> {
        for _ in 0..COMMIT_ATTEMPTS {
            let old = self.backend().tip()?;
            if read_materialized(&self.locs) != old && old.is_some() {
                let written = self.backend().reconcile(&self.locs)?;
                self.ingest_materialized(&written)?;
            }
            let g = self.backend();
            let repo = g.repo();
            let index = repo.scratch_index(self.locs.data_index_path());
            index.reset(old.as_ref()).map_err(git_error)?;
            let tracked: HashSet<String> = index.paths().map_err(git_error)?.into_iter().collect();
            let mut pending = Vec::new();
            let mut skipped = Vec::new();
            let mut bad = Vec::new();
            for f in data_op_files(&self.locs.data_dir)? {
                if tracked.contains(&f.tree_path) {
                    continue;
                }
                let Some((dir, rel)) = split_op_path(&f.tree_path) else {
                    continue;
                };
                let ours = dir == g.tree_prefix;
                let problem = if !f.regular {
                    Some(BadFile {
                        path: rel.to_string(),
                        reason: "bad_path".into(),
                        detail: "not a regular file".into(),
                    })
                } else {
                    let bytes = std::fs::read(&f.abs)
                        .map_err(|e| crate::error::io_error("read", &f.abs, e))?;
                    check_change_bytes(rel, bytes)
                        .err()
                        .map(|e| crate::error::bad_file(&e))
                };
                match problem {
                    None => pending.push(f),
                    Some(b) if ours => bad.push(b),
                    Some(_) => skipped.push(f.tree_path.clone()),
                }
            }
            if !bad.is_empty() {
                // The refresh just before ingested or rejected every new file, so these are
                // known pending files changed in place.
                self.block_known_files(&bad)?;
                return Err(Error::invalid_data(bad));
            }
            if !skipped.is_empty() {
                report.warn(
                    "skipped_invalid",
                    format!(
                        "{} invalid pending change files of other projects in this data repo were \
                         not committed",
                        skipped.len()
                    ),
                    skipped,
                );
            }
            let mut records = Vec::new();
            if !pending.is_empty() {
                let abs: Vec<PathBuf> = pending.iter().map(|f| f.abs.clone()).collect();
                let ids = repo.hash_files(&abs, true).map_err(git_error)?;
                records = pending
                    .iter()
                    .zip(ids)
                    .map(|(f, id)| IndexRecord::file(f.tree_path.clone(), id))
                    .collect();
            }
            if records.is_empty() {
                self.correct_committed_flags(&tracked, &[])?;
                return Ok(());
            }
            let n = records.len();
            if old.is_none() && g.is_repo_mode() {
                // A new data branch also gets this project's `.gitattributes`.
                let blob = repo
                    .hash_bytes(matyan_git::ATTRIBUTES_CONTENT, true)
                    .map_err(git_error)?;
                records.push(IndexRecord::file(
                    g.tree_path(matyan_git::ATTRIBUTES_FILE),
                    blob,
                ));
            }
            let message = format!(
                "matyan: {} from {}",
                plural(n, "change"),
                self.settings.machine
            );
            let out = repo
                .commit_records(&CommitRequest {
                    branch: &g.branch,
                    index_file: &self.locs.data_index_path(),
                    parent: old.as_ref(),
                    records: &records,
                    message: &message,
                })
                .map_err(git_error)?;
            match out {
                CommitOutcome::Committed { commit } => {
                    crash(opts, CrashPoint::AfterCommitRef)?;
                    write_materialized(&self.locs, &commit)?;
                    let new_paths: Vec<String> =
                        pending.iter().map(|f| f.tree_path.clone()).collect();
                    self.correct_committed_flags(&tracked, &new_paths)?;
                    report.committed += n;
                    report.commit = Some(commit.to_string());
                    return Ok(());
                }
                CommitOutcome::RefMoved { .. } => continue,
            }
        }
        report.status = SyncStatus::Error;
        Err(Error::new(
            ErrorCode::Sync,
            "the data branch kept moving while the pending changes were committed; is another \
             program changing it?",
        ))
    }

    /// P-commit step 11: `committed = 1` for this project's pending rows whose file is now in
    /// the branch, and the same in the other projects' indexes (repo mode).
    fn correct_committed_flags(&mut self, tracked: &HashSet<String>, new: &[String]) -> Result<()> {
        let new: HashSet<&str> = new.iter().map(String::as_str).collect();
        let g = self.backend();
        let now: Vec<String> = self
            .index
            .pending_changes()?
            .into_iter()
            .filter(|f| {
                let t = g.tree_path(&f.path);
                tracked.contains(&t) || new.contains(t.as_str())
            })
            .map(|f| f.path)
            .collect();
        let repo_mode = g.is_repo_mode();
        self.mark_committed(&now)?;
        if repo_mode {
            for other in self.other_indexes() {
                let paths: Vec<String> = other
                    .index
                    .pending_changes()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|f| {
                        let t = join_prefix(&other.prefix, &f.path);
                        tracked.contains(&t) || new.contains(t.as_str())
                    })
                    .map(|f| f.path)
                    .collect();
                if !paths.is_empty() {
                    let _ = other.index.set_committed_paths(paths.iter(), true);
                }
            }
        }
        Ok(())
    }

    /// S3: the fetch, with `last_fetch` updated. `None` when the remote has no branch yet.
    fn sync_fetch(
        &self,
        remote: &str,
        branch: &str,
        report: &mut SyncReport,
    ) -> Result<Option<ObjectId>> {
        let path = self.locs.last_fetch_path();
        let mut lf = LastFetch::load(&path);
        let now = fsutil::format_utc(fsutil::now_ms());
        lf.attempt_at = Some(now.clone());
        let fetched = self.backend().repo().fetch_branch(remote, branch);
        let r = match fetched {
            Ok(FetchOutcome::Fetched { tip, rewritten, .. }) => {
                if rewritten {
                    report.warn(
                        "remote_rewritten",
                        format!(
                            "{remote}/{branch} was rewritten (force-pushed); the merge keeps every \
                             change the rewrite dropped and pushes them back"
                        ),
                        Vec::new(),
                    );
                }
                Some(tip)
            }
            Ok(FetchOutcome::NoRemoteBranch) => None,
            Err(e) => {
                lf.error = Some(FetchError {
                    kind: e.remote_failure().as_str().into(),
                    message: last_line(&e),
                });
                let _ = lf.save(&path);
                report.last_fetch = lf.ok_at.clone();
                return Err(remote_error(report, "fetch", &e));
            }
        };
        lf.ok_at = Some(now);
        lf.error = None;
        lf.save(&path)?;
        report.last_fetch = lf.ok_at.clone();
        Ok(r)
    }

    /// S4 under `write.lock`: P-merge of `r` (P-gate first), P-reconcile, ingest.
    fn sync_merge(
        &mut self,
        r: &ObjectId,
        remote: &str,
        opts: &SyncOptions,
        report: &mut SyncReport,
    ) -> Result<()> {
        self.remove_index_lock();
        let h = self.backend().tip()?;
        if h.is_some() && read_materialized(&self.locs) != h {
            let written = self.backend().reconcile(&self.locs)?;
            self.ingest_materialized(&written)?;
        }
        let g = self.backend();
        let repo = g.repo();
        let branch = g.branch.clone();
        match &h {
            None => {
                // The data repo had no branch here (an empty remote at clone time): the gate
                // with the empty tree as H, then take R (runtime.md section 12).
                let changes = repo.changes(None, r).map_err(git_error)?;
                self.gate(&changes, r, remote, report)?;
                match repo
                    .update_ref(&g.branch_ref(), r, None, "matyan: init from remote")
                    .map_err(git_error)?
                {
                    RefUpdate::Updated => {}
                    RefUpdate::Moved { .. } => return Err(branch_moved(&branch)),
                }
            }
            Some(h) => {
                let incoming = repo.inspect_incoming(h, r).map_err(git_error)?;
                if incoming.relation == Relation::UpToDate {
                    self.clear_refused();
                    return Ok(());
                }
                self.gate(&incoming.changes, r, remote, report)?;
                let g = self.backend();
                let repo = g.repo();
                let message = format!("matyan: merge {remote}/{branch}");
                let out = repo
                    .merge_incoming(&MergeRequest {
                        branch: &branch,
                        index_file: &self.locs.data_index_path(),
                        incoming: &incoming,
                        apply_non_op: true,
                        message: &message,
                    })
                    .map_err(git_error)?;
                if let MergeOutcome::RefMoved { .. } = out {
                    return Err(branch_moved(&branch));
                }
            }
        }
        crash(opts, CrashPoint::AfterMergeRef)?;
        self.clear_refused();
        let written = self.backend().reconcile(&self.locs)?;
        report.received += written.len();
        self.ingest_materialized(&written)?;
        self.after_receive(&written, report)?;
        Ok(())
    }

    /// Ingests files P-reconcile wrote: this project's through a refresh, marked committed;
    /// the other projects' (repo mode) into their indexes on this machine, if any.
    fn ingest_materialized(&mut self, written: &[String]) -> Result<()> {
        if written.is_empty() {
            return Ok(());
        }
        let g = self.backend();
        let ours: Vec<String> = written
            .iter()
            .filter_map(|p| g.project_rel(p).map(str::to_string))
            .collect();
        let repo_mode = g.is_repo_mode();
        self.refresh_locked()?;
        self.mark_committed(&ours)?;
        if repo_mode {
            self.ingest_other_projects(written);
        }
        Ok(())
    }

    /// After a merge: received tickets, the duplicate-replica check, clock skew.
    fn after_receive(&mut self, written: &[String], report: &mut SyncReport) -> Result<()> {
        let g = self.backend();
        let ours: Vec<String> = written
            .iter()
            .filter_map(|p| g.project_rel(p).map(str::to_string))
            .collect();
        let own = self.replica.clone();
        let now = self.clock.now_ms();
        let mut tickets: BTreeSet<TicketId> = BTreeSet::new();
        let mut duplicate = false;
        let mut skewed = Vec::new();
        for rel in &ours {
            let Some(id) = change_id_of_path(rel) else {
                continue;
            };
            tickets.extend(self.index.tickets_of_change(&id)?);
            if let Some(f) = self.index.change_file(&id)? {
                if own.as_ref() == Some(&f.replica) {
                    duplicate = true;
                }
                if f.hlc.wall_ms > now + SKEW_MS {
                    skewed.push(format!(
                        "{rel} by {} is {} minutes ahead",
                        f.actor_id,
                        (f.hlc.wall_ms - now) / 60_000
                    ));
                }
            }
        }
        report
            .received_tickets
            .extend(tickets.into_iter().map(|t| t.to_string()));
        if duplicate {
            let r = matyan_store::replica::regenerate_replica(
                &self.locs.state_dir,
                Some(&self.settings.machine),
            )?;
            let msg = format!(
                "a received change carries this replica's ID {}, so another state dir shares \
                 it (a copied home or repo); this replica now uses {}",
                own.map(|o| o.to_string()).unwrap_or_default(),
                r.id
            );
            self.replica = Some(r.id);
            self.warn("duplicate_replica", None, msg.clone());
            report.warn("duplicate_replica", msg, Vec::new());
        }
        if !skewed.is_empty() {
            report.warn(
                "clock_skew",
                format!(
                    "{} received changes are dated more than 10 minutes ahead of this machine's \
                     clock",
                    skewed.len()
                ),
                skewed,
            );
        }
        Ok(())
    }

    /// The P-gate (runtime.md section 9.4) on a classified diff: only additions of regular
    /// files on op paths, each a valid change at its project-relative path. Non-op paths are
    /// listed in a warning and kept. On a refusal: the report's `rejected`, the `refused`
    /// record of `last_fetch`, and `E_REMOTE_INVALID`.
    fn gate(
        &self,
        changes: &Changes,
        r: &ObjectId,
        remote: &str,
        report: &mut SyncReport,
    ) -> Result<()> {
        let repo = self.backend().repo();
        let mut rejected: Vec<RejectedPath> = changes
            .rejected
            .iter()
            .map(|x| RejectedPath {
                path: x.path.clone(),
                reason: x.reason.as_str().to_string(),
                detail: String::new(),
            })
            .collect();
        let ids: Vec<ObjectId> = changes.additions.iter().map(|a| a.blob.clone()).collect();
        for (blob, add) in repo.blobs(&ids).zip(&changes.additions) {
            let blob = blob.map_err(git_error)?;
            let Some((dir, rel)) = split_op_path(&add.path) else {
                continue;
            };
            if !safe_project_dir(dir) {
                rejected.push(RejectedPath {
                    path: add.path.clone(),
                    reason: "bad_path".into(),
                    detail: UNSAFE_DIR_DETAIL.into(),
                });
                continue;
            }
            let version = serde_json::from_slice::<serde_json::Value>(&blob.data)
                .ok()
                .and_then(|v| v.get("v").cloned());
            match check_change_bytes(rel, blob.data) {
                Ok(_) => {}
                Err(f) => {
                    let detail = if f.reason == matyan_core::InvalidReason::UnsupportedVersion {
                        format!(
                            "remote has format version {}; upgrade Matyan",
                            version.map(|v| v.to_string()).unwrap_or_else(|| "?".into())
                        )
                    } else {
                        f.detail.clone()
                    };
                    rejected.push(RejectedPath {
                        path: add.path.clone(),
                        reason: f.code().to_string(),
                        detail,
                    });
                }
            }
        }
        if !changes.non_op.is_empty() {
            let paths: Vec<String> = changes
                .non_op
                .iter()
                .map(|e| e.path.clone())
                .filter(|p| !p.ends_with(matyan_git::ATTRIBUTES_FILE))
                .collect();
            if !paths.is_empty() {
                let n = paths.len();
                report.warn(
                    "ignored_paths",
                    format!(
                        "{n} non-op paths came in; they are kept in the data branch and never read"
                    ),
                    paths.into_iter().take(IGNORED_SHOWN).collect(),
                );
            }
        }
        if rejected.is_empty() {
            return Ok(());
        }
        let branch = self.backend().branch.clone();
        report.status = SyncStatus::Rejected;
        report.rejected = rejected.clone();
        let path = self.locs.last_fetch_path();
        let mut lf = LastFetch::load(&path);
        lf.refused = Some(RefusedFetch {
            commit: r.to_string(),
            remote: remote.to_string(),
            branch: branch.clone(),
            at: fsutil::format_utc(fsutil::now_ms()),
            files: rejected.clone(),
        });
        lf.save(&path)?;
        let upgrade = rejected
            .iter()
            .find(|x| x.reason == "unsupported_version")
            .map(|x| format!("; {}", x.detail))
            .unwrap_or_default();
        let mut message = format!(
            "the fetched data from {remote}/{branch} ({}) failed validation: {} bad paths; nothing \
             was merged and local data is unchanged{upgrade}",
            &r.as_str()[..12.min(r.as_str().len())],
            rejected.len()
        );
        for x in rejected.iter().take(5) {
            message.push_str(&format!("\n  {}: {}", x.path, x.reason));
            if !x.detail.is_empty() {
                message.push_str(&format!(": {}", x.detail));
            }
        }
        if rejected.len() > 5 {
            message.push_str(&format!("\n  ... and {} more", rejected.len() - 5));
        }
        Err(Error::new(ErrorCode::RemoteInvalid, message).with_hint(
            "ask the human to run `matyan doctor`; the remote must be fixed with a normal commit",
        ))
    }

    fn clear_refused(&self) {
        let path = self.locs.last_fetch_path();
        let mut lf = LastFetch::load(&path);
        if lf.refused.take().is_some() {
            let _ = lf.save(&path);
        }
    }

    /// Active claims of actors on this machine: (ticket, holder).
    fn local_claims(&self) -> Result<Vec<(TicketId, String)>> {
        let prefix = format!("{}/", self.settings.machine);
        let now = self.clock.now_ms();
        let list = self.index.list(&ListQuery {
            claim: ClaimFilter::Claimed,
            now_ms: now,
            lease_rule: self.lease_rule,
            include_deleted: true,
            ..ListQuery::default()
        })?;
        Ok(list
            .into_iter()
            .filter_map(|s| {
                let h = s.claimed_by_at(now, self.lease_rule)?.to_string();
                h.starts_with(&prefix).then_some((s.id, h))
            })
            .collect())
    }

    /// New conflicts, lost claims, `pending_during_sync`, `last_fetch`: best effort.
    fn finish_report(
        &mut self,
        report: &mut SyncReport,
        start_seq: u64,
        held: &[(TicketId, String)],
    ) {
        if let Ok(c) = self.conflicts_now(&ConflictFilter {
            since_seq: Some(start_seq),
            ..ConflictFilter::default()
        }) {
            report.new_conflicts = c;
        }
        let received: BTreeSet<&str> = report.received_tickets.iter().map(String::as_str).collect();
        let now = self.clock.now_ms();
        for (t, holder) in held {
            if !received.contains(t.as_str()) {
                continue;
            }
            let Ok(Some(s)) = self.index.summary(t) else {
                continue;
            };
            let current = s.claimed_by_at(now, self.lease_rule).map(str::to_string);
            if current.as_deref() != Some(holder.as_str()) {
                report.claims_lost.push(ClaimLost {
                    ticket: t.to_string(),
                    actor: holder.clone(),
                    winner: current,
                });
            }
        }
        if let Ok(n) = self.index.pending_count()
            && n > 0
            && report.status != SyncStatus::Rejected
        {
            report.warn(
                "pending_during_sync",
                format!(
                    "pending_during_sync {n}: {} written while the sync ran stay pending for the \
                     next sync",
                    plural(n as usize, "change")
                ),
                Vec::new(),
            );
        }
        if report.last_fetch.is_none() {
            report.last_fetch = LastFetch::load(&self.locs.last_fetch_path()).ok_at;
        }
        if report.head.is_none()
            && let Ok(t) = self.backend().tip()
        {
            report.head = t.map(|t| t.to_string());
        }
    }

    // ----- other projects of the data repo (repo mode) ------------------------------------

    /// The indexes of the other projects of this data repo that this machine has opened, with
    /// their tree prefixes (from the index binding `repo:<url>#<path>`).
    fn other_indexes(&self) -> Vec<OtherIndex> {
        let Some(repo_dir) = &self.locs.repo_dir else {
            return Vec::new();
        };
        let Ok(rd) = std::fs::read_dir(repo_dir.join("state")) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry in rd.flatten() {
            let dir = entry.path();
            if dir == self.locs.state_dir || !dir.join("index.sqlite").exists() {
                continue;
            }
            let Ok(index) = Index::open_in_state_dir(&dir, crate::fold::FOLD_VERSION) else {
                continue;
            };
            if !matches!(index.status(), Ok(matyan_index::IndexStatus::Ready)) {
                continue;
            }
            let Ok(Some((_, location))) = index.binding() else {
                continue;
            };
            let Ok(DataLocation::Repo { path, .. }) = DataLocation::parse(&location) else {
                continue;
            };
            out.push(OtherIndex {
                index,
                prefix: tree_prefix_of(&path),
            });
        }
        out
    }

    /// Ingests received files of the other projects into their indexes, marked committed, so
    /// their pending counts stay right.
    fn ingest_other_projects(&mut self, written: &[String]) {
        let now = self.clock.now_ms();
        for other in self.other_indexes() {
            let mut items = Vec::new();
            for p in written {
                let Some((dir, rel)) = split_op_path(p) else {
                    continue;
                };
                if dir != other.prefix {
                    continue;
                }
                let Ok(abs) = fsutil::join_rel_checked(&self.locs.data_dir, p) else {
                    continue;
                };
                let Ok(bytes) = std::fs::read(&abs) else {
                    continue;
                };
                let Ok(loaded) = check_change_bytes(rel, bytes) else {
                    continue;
                };
                items.push(
                    IngestItem::new(loaded.record)
                        .with_path(rel.to_string())
                        .with_mtime_ns(mtime_ns_of(&abs).unwrap_or(0))
                        .with_committed(true),
                );
            }
            if !items.is_empty() {
                let _ = other.index.ingest_and_refold(
                    &items,
                    now,
                    crate::fold::fold_ticket,
                    crate::fold::fold_project,
                );
            }
        }
    }
}

fn join_prefix(prefix: &str, rel: &str) -> String {
    if prefix.is_empty() {
        rel.to_string()
    } else {
        format!("{prefix}/{rel}")
    }
}

fn crash(opts: &SyncOptions, at: CrashPoint) -> Result<()> {
    if opts.crash_at == Some(at) {
        Err(Error::internal(format!("simulated crash at {at:?}")))
    } else {
        Ok(())
    }
}

fn branch_moved(branch: &str) -> Error {
    Error::new(
        ErrorCode::Sync,
        format!(
            "the data branch {branch} moved during the merge; it was changed outside Matyan. \
             Nothing was merged; run `matyan doctor`"
        ),
    )
}

/// The most informative line(s) of a git error's stderr: its `fatal:`, `error:` and `ERROR:`
/// lines (at most two, joined), else its last non-empty line, else the error itself. Git often
/// ends with advice (`and the repository exists.`) after the line that says what went wrong.
fn last_line(e: &GitError) -> String {
    let all = e.stderr_tail(50);
    key_lines(&all).unwrap_or_else(|| e.to_string())
}

fn key_lines(stderr: &str) -> Option<String> {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let key: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|l| {
            let l = l.strip_prefix("remote: ").unwrap_or(l);
            l.starts_with("fatal:") || l.starts_with("error:") || l.starts_with("ERROR:")
        })
        .take(2)
        .collect();
    if key.is_empty() {
        lines.last().map(|l| l.to_string())
    } else {
        Some(key.join(" "))
    }
}

/// A failed network command (`fetch`, `push`) as `E_SYNC`, with the report's status and
/// `git_stderr`.
fn remote_error(report: &mut SyncReport, what: &str, e: &GitError) -> Error {
    let kind = e.remote_failure();
    report.status = match kind {
        matyan_git::RemoteFailure::Auth => SyncStatus::Auth,
        matyan_git::RemoteFailure::Offline => SyncStatus::Offline,
        matyan_git::RemoteFailure::Error => SyncStatus::Error,
    };
    let tail = e.stderr_tail(5);
    report.git_stderr = (!tail.is_empty()).then(|| tail.clone());
    let hint = match kind {
        matyan_git::RemoteFailure::Auth => {
            "run `matyan sync` in a terminal, or set up a credential helper or ssh-agent; local \
             changes are safe"
        }
        _ => "retry later; local changes are safe",
    };
    Error::new(
        ErrorCode::Sync,
        format!("{what} failed ({}): {}", kind.as_str(), last_line(e)),
    )
    .with_hint(hint)
}

#[cfg(test)]
mod key_line_tests {
    use super::key_lines;

    #[test]
    fn the_fatal_and_error_lines_win_over_the_advice() {
        let ssh = "ERROR: Repository not found.\nfatal: Could not read from remote repository.\n\n\
                   Please make sure you have the correct access rights\nand the repository \
                   exists.\n";
        assert_eq!(
            key_lines(ssh).as_deref(),
            Some("ERROR: Repository not found. fatal: Could not read from remote repository.")
        );
        assert_eq!(
            key_lines("hint: something\nlast words\n").as_deref(),
            Some("last words")
        );
        assert_eq!(key_lines(""), None);
    }
}
