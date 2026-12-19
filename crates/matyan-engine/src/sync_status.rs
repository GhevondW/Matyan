//! Status (runtime.md section 11; cli.md section 6.19): what is pending, ahead and behind, the
//! last fetch, and the notices that depend on them (`sync_stale`, `sync_refused`; mcp.md
//! section 4.5). Every value is cheap and read without a lock; the git side is cached per
//! (`tip`, tracking ref) pair.

use std::collections::BTreeMap;

use matyan_git::tracking_ref;
use serde::Serialize;

use crate::dto::StampDto;
use crate::error::Result;
use crate::gitmode::{StatusCacheEntry, git_error};
use crate::notices::Notice;
use crate::open::Engine;
use crate::read::InboxCounts;
use crate::settings::Category;
use crate::sync::{FetchError, LastFetch, RefusedFetch, STALE_AFTER_MS};

/// The sync side of the status: what other machines don't have yet, and what they have that
/// this one hasn't merged, as of the last fetch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SyncState {
    /// `branch`, `repo` or `dir`.
    pub mode: String,
    pub remote: Option<String>,
    pub branch: Option<String>,
    /// Changes not committed to the data branch yet (`committed = 0`).
    pub pending: u64,
    /// Committed change files the remote lacks (all of them with no tracking ref).
    pub unpushed: u64,
    /// Change files on the remote that the branch lacks, as of the last fetch; `None` without
    /// a fetch.
    pub incoming: Option<u64>,
    pub ahead: Option<u64>,
    pub behind: Option<u64>,
    /// The last successful fetch, RFC 3339.
    pub last_fetch: Option<String>,
    /// How long ago that was, in milliseconds.
    pub last_fetch_age_ms: Option<u64>,
    /// The last attempt, RFC 3339.
    pub last_attempt: Option<String>,
    /// Why the last attempt failed.
    pub last_error: Option<FetchError>,
    /// Incoming data the gate refused and that was not merged since.
    pub refused: Option<RefusedFetch>,
    /// A remote is configured and the last fetch is more than 24 hours old, or there never was
    /// one (the `sync_stale` notice).
    pub stale: bool,
}

impl SyncState {
    /// The state notices of mcp.md 4.5 that apply now: `sync_refused` and `sync_stale`. The
    /// MCP server sends each once when it starts or changes.
    pub fn notices(&self) -> Vec<Notice> {
        let mut out = Vec::new();
        if let Some(r) = &self.refused {
            out.push(state_notice(
                "sync_refused",
                format!(
                    "the last fetch brought {} invalid change files; nothing was merged and local \
                     data is safe. Ask the human to run \"matyan doctor\".",
                    r.files.len()
                ),
            ));
        }
        if self.stale {
            let n = self.pending + self.unpushed;
            let when = match self.last_fetch_age_ms {
                Some(ms) => format!("last fetch {} ago", crate::ops::format_dur(ms)),
                None => "no fetch yet".to_string(),
            };
            out.push(state_notice(
                "sync_stale",
                format!("{when}; {n} local changes not pushed. Call sync when convenient."),
            ));
        }
        out
    }

    /// `4 pending changes; ahead 1, behind 3 as of the last fetch (12 min ago); remote origin`.
    pub fn human_line(&self) -> String {
        if self.mode == "dir" {
            return format!("{} pending changes; dir: data has no sync", self.pending);
        }
        let mut s = format!(
            "{} pending change{}",
            self.pending,
            if self.pending == 1 { "" } else { "s" }
        );
        match (&self.remote, self.ahead, self.behind) {
            (None, _, _) => s.push_str(&format!(
                "; {} committed, no remote configured",
                self.unpushed
            )),
            (Some(r), Some(a), Some(b)) => {
                let age = self
                    .last_fetch_age_ms
                    .map(|ms| format!(" ({} ago)", crate::ops::format_dur(ms)))
                    .unwrap_or_default();
                s.push_str(&format!(
                    "; ahead {a}, behind {b} as of the last fetch{age}; remote {r}"
                ));
            }
            (Some(r), _, _) => s.push_str(&format!(
                "; {} unpushed; never fetched; remote {r}",
                self.unpushed
            )),
        }
        s
    }
}

fn state_notice(kind: &str, message: String) -> Notice {
    Notice {
        kind: kind.into(),
        subject: None,
        message,
        actor: None,
        reason: None,
        at: None,
        items: Vec::new(),
        conflict: None,
        ask: None,
    }
}

/// `matyan status` (cli.md 6.19 JSON, plus `mode`, `branch`, `data_dir`, `sync` and
/// `warnings`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatusReport {
    pub project: String,
    pub prefix: String,
    pub manifest: String,
    pub data: String,
    pub trusted: bool,
    pub replica: Option<String>,
    pub remote: Option<String>,
    pub pending: u64,
    pub unpushed: u64,
    pub incoming: Option<u64>,
    pub ahead: Option<u64>,
    pub behind: Option<u64>,
    pub last_fetch: Option<String>,
    /// Non-deleted tickets per category.
    pub counts: BTreeMap<String, u64>,
    pub inbox: InboxCounts,
    pub context_changed: Option<StampDto>,
    pub mode: String,
    pub branch: Option<String>,
    /// The data dir (where the project dir lives).
    pub data_dir: String,
    pub sync: SyncState,
    /// One line each: clock skew, the last refused fetch, the last failed fetch, an untrusted
    /// project.
    pub warnings: Vec<String>,
}

impl StatusReport {
    /// The human text of cli.md 6.19.
    pub fn human_text(&self) -> String {
        let mut s = format!(
            "project   {} (prefix {}), {}\n",
            self.project,
            self.prefix,
            if self.trusted {
                "trusted"
            } else {
                "not trusted"
            }
        );
        s.push_str(&format!("manifest  {}\n", self.manifest));
        s.push_str(&format!(
            "data      {} (data dir {})\n",
            self.data, self.data_dir
        ));
        s.push_str(&format!(
            "replica   {}\n",
            self.replica
                .as_deref()
                .unwrap_or("none yet (no write on this machine)")
        ));
        s.push_str(&format!("sync      {}\n", self.sync.human_line()));
        let counts: Vec<String> = Category::ALL
            .iter()
            .map(|c| {
                format!(
                    "{} {}",
                    self.counts.get(c.as_str()).copied().unwrap_or(0),
                    c.as_str()
                )
            })
            .collect();
        s.push_str(&format!("tickets   {}\n", counts.join(", ")));
        let i = &self.inbox;
        s.push_str(&format!(
            "inbox     {} ask{}, {} conflict{}, {} in review\n",
            i.asks,
            if i.asks == 1 { "" } else { "s" },
            i.conflicts,
            if i.conflicts == 1 { "" } else { "s" },
            i.review
        ));
        if let Some(c) = &self.context_changed {
            let when = c.hlc.get(..16).unwrap_or(&c.hlc).replace('T', " ");
            s.push_str(&format!("context   last changed {when} by {}\n", c.actor));
        }
        for w in &self.warnings {
            s.push_str(&format!("warning: {w}\n"));
        }
        s
    }
}

impl Engine {
    /// The sync side of the status (runtime.md section 11), without a refresh or a lock: the
    /// `pending` count from the index, the rest from git and `last_fetch`.
    pub fn sync_state(&mut self) -> Result<SyncState> {
        let pending = self.index.pending_count()?;
        let mode = self.locs.data.kind().to_string();
        let Some(g) = self.git.as_mut() else {
            return Ok(SyncState {
                mode,
                pending,
                ..SyncState::default()
            });
        };
        let lf = LastFetch::load(&self.locs.last_fetch_path());
        let repo = g.repo.as_ref().expect("open_repo was called");
        let b = g.branch_ref();
        let t = g.remote.as_deref().map(|r| tracking_ref(r, &g.branch));
        let mut names = vec![b.as_str()];
        if let Some(t) = &t {
            names.push(t);
        }
        let refs = repo.read_refs(&names).map_err(git_error)?;
        let key = (
            refs.get(&b).cloned(),
            t.as_ref().and_then(|t| refs.get(t).cloned()),
        );
        let status = match &g.status_cache {
            Some(c) if c.key == key => c.status.clone(),
            _ => {
                let st = repo
                    .branch_status(&g.branch, g.remote.as_deref())
                    .map_err(git_error)?;
                g.status_cache = Some(StatusCacheEntry {
                    key: key.clone(),
                    status: st.clone(),
                });
                st
            }
        };
        let fetched = status.tracking.is_some();
        let now = self.clock.now_ms();
        let ok_ms = lf.ok_ms();
        let age = ok_ms.map(|ms| now.saturating_sub(ms));
        let has_remote = g.remote.is_some();
        Ok(SyncState {
            mode,
            remote: g.remote.clone(),
            branch: Some(g.branch.clone()),
            pending,
            unpushed: status.unpushed as u64,
            incoming: (has_remote && fetched).then_some(status.incoming as u64),
            ahead: (has_remote && fetched).then_some(status.ahead),
            behind: (has_remote && fetched).then_some(status.behind),
            last_fetch: lf.ok_at.clone(),
            last_fetch_age_ms: age,
            last_attempt: lf.attempt_at.clone(),
            last_error: lf.error.clone(),
            refused: lf.refused.clone(),
            stale: has_remote && age.is_none_or(|a| a > STALE_AFTER_MS),
        })
    }

    /// `matyan status` (cli.md 6.19): the project, the sync state, ticket counts, the inbox
    /// and the context's last change.
    pub fn status(&mut self) -> Result<StatusReport> {
        self.op(|e| {
            let counts = e.status_counts()?;
            let inbox = e.inbox_counts()?;
            let context_changed = e.context_changed()?;
            let sync = e.sync_state()?;
            let mut warnings = Vec::new();
            let now = e.clock.now_ms();
            if let Some(max) = e.index.max_hlc()?
                && max.wall_ms > now + 600_000
            {
                warnings.push(format!(
                    "clock skew: the newest change is dated {} minutes ahead of this machine's \
                     clock",
                    (max.wall_ms - now) / 60_000
                ));
            }
            if let Some(r) = &sync.refused {
                warnings.push(format!(
                    "the last fetch ({}) refused {} invalid paths from {}/{}; nothing was merged. \
                     Run `matyan doctor`",
                    r.at,
                    r.files.len(),
                    r.remote,
                    r.branch
                ));
            }
            if let Some(err) = &sync.last_error {
                warnings.push(format!(
                    "the last fetch ({}) failed ({}): {}",
                    sync.last_attempt.as_deref().unwrap_or("?"),
                    err.kind,
                    err.message
                ));
            }
            if !e.trusted {
                warnings.push(format!(
                    "the project is not trusted on this machine; run `matyan trust` in {}",
                    e.locs.manifest_dir.display()
                ));
            }
            let data_dir = match e.locs.data_dir.strip_prefix(&e.locs.manifest_dir) {
                Ok(rel) => rel.to_string_lossy().into_owned(),
                Err(_) => e.locs.data_dir.to_string_lossy().into_owned(),
            };
            Ok(StatusReport {
                project: e.locs.project.clone(),
                prefix: e.prefix().to_string(),
                manifest: e.locs.manifest_path.to_string_lossy().into_owned(),
                data: e.data_string(),
                trusted: e.trusted,
                replica: e.replica.as_ref().map(ToString::to_string),
                remote: sync.remote.clone(),
                pending: sync.pending,
                unpushed: sync.unpushed,
                incoming: sync.incoming,
                ahead: sync.ahead,
                behind: sync.behind,
                last_fetch: sync.last_fetch.clone(),
                counts,
                inbox,
                context_changed,
                mode: sync.mode.clone(),
                branch: sync.branch.clone(),
                data_dir,
                sync,
                warnings,
            })
        })
    }
}
