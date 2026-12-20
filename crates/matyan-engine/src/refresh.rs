//! The read path: refresh (runtime.md section 6).
//!
//! 1. A new `epoch` (another process rebuilt the index) reopens the index.
//! 2. Every month directory under `ops/` is stat-ed; one is listed again only if its mtime
//!    differs from `dirs.mtime_ns`, or it was listed less than 2 seconds after its last change
//!    (the "racy" rule). Directories that hold rejected files are always listed.
//! 3. New names are candidates; known names that are gone are missing files.
//! 4. With candidates or missing files, `write.lock` is taken, the directories are listed
//!    again, candidates are validated and ingested in one transaction; invalid files are
//!    recorded in `rejected` and block the project (`E_INVALID_DATA`), as do missing files;
//!    stale temp files are deleted.
//! 5. Long-lived processes list everything at start and at least every 60 seconds.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use matyan_index::{DirEntry, Index, IngestItem, Rejected};
use matyan_store::changes::{self, LoadedChange, list_ops_months, month_dirs, scan_listing};
use matyan_store::{Locations, fsutil};
use serde::Serialize;

use crate::clock::system_now_ms;
use crate::error::{BadFile, Error, Result};
use crate::fold;
use crate::open::Engine;

/// What a refresh found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RefreshReport {
    /// Changes ingested by this refresh.
    pub ingested: usize,
    /// Tickets refolded.
    pub tickets: Vec<String>,
    /// Conflicts first found by this refresh.
    pub new_conflicts: Vec<String>,
    /// Another process rebuilt the index.
    pub new_epoch: bool,
    /// The index `seq` after the refresh.
    pub seq: u64,
}

const RACY_MS: u64 = 2000;
const FULL_LISTING_EVERY: Duration = Duration::from_secs(60);
const SKEW_MS: u64 = 10 * 60 * 1000;

fn mtime_ns(t: Option<SystemTime>) -> i64 {
    t.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0)
}

fn dir_key(month: &str) -> String {
    format!("ops/{month}")
}

/// Index items for loaded change files, with their paths and mtimes.
pub(crate) fn ingest_items(locs: &Locations, loaded: &[LoadedChange]) -> Vec<IngestItem> {
    loaded
        .iter()
        .map(|c| {
            let path = fsutil::join_rel(&locs.project_dir, &c.rel_path);
            let m = std::fs::metadata(&path)
                .ok()
                .and_then(|m| m.modified().ok());
            IngestItem::new(c.record.clone())
                .with_path(c.rel_path.clone())
                .with_mtime_ns(mtime_ns(m))
                .with_committed(false)
        })
        .collect()
}

/// A `rejected` row for a bad file.
pub(crate) fn rejected_row(f: &BadFile) -> Rejected {
    Rejected {
        path: f.path.clone(),
        reason: format!("{}: {}", f.reason, f.detail),
        checked_at_ms: system_now_ms(),
    }
}

fn bad_from_row(r: &Rejected) -> BadFile {
    let (reason, detail) = r
        .reason
        .split_once(": ")
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .unwrap_or_else(|| (r.reason.clone(), String::new()));
    BadFile {
        path: r.path.clone(),
        reason,
        detail,
    }
}

struct Plan {
    /// Month dirs to list, with their current mtimes.
    months: BTreeMap<String, i64>,
    /// Recorded dirs that are gone.
    vanished: Vec<String>,
}

impl Engine {
    /// Refreshes from the change files (runtime.md section 6). Fails with `E_INVALID_DATA` when
    /// the project is blocked, and with `E_LOCKED` when new files can't be ingested in time.
    pub fn refresh(&mut self) -> Result<RefreshReport> {
        let full = self.long_lived
            && self
                .last_full_listing
                .is_none_or(|t| t.elapsed() >= FULL_LISTING_EVERY);
        self.refresh_with(full, false)
    }

    /// A refresh that lists every directory.
    pub fn refresh_full(&mut self) -> Result<RefreshReport> {
        self.refresh_with(true, false)
    }

    /// A refresh run while this engine already holds `write.lock`.
    pub(crate) fn refresh_locked(&mut self) -> Result<RefreshReport> {
        debug_assert!(self.write_lock.is_some());
        self.refresh_with(false, true)
    }

    fn refresh_with(&mut self, full: bool, locked: bool) -> Result<RefreshReport> {
        let mut report = RefreshReport::default();
        let version = self.index.version()?;
        if version.epoch != self.epoch {
            if !self.epoch.is_empty() {
                report.new_epoch = true;
                self.index = crate::open::open_index(&self.locs)?;
                self.views_seq = None;
            }
            self.ensure_index()?;
        }
        if !self.locs.ops_dir().exists() {
            self.with_write_lock(|e| e.restore_data_dir())?;
        }
        if full {
            self.last_full_listing = Some(Instant::now());
        }
        let rejected = self.index.rejected()?;
        let stale = !self.index.stale()?.is_empty();
        let plan = self.plan_listing(full, &rejected)?;
        if plan.months.is_empty() && plan.vanished.is_empty() && rejected.is_empty() && !stale {
            self.blocked.clear();
            report.seq = self.index.version()?.seq;
            return Ok(report);
        }

        // Look before taking the lock: maybe nothing is new.
        let months: Vec<&str> = plan.months.keys().map(String::as_str).collect();
        let listing = list_ops_months(&self.locs.project_dir, &months)?;
        let known = self.known_paths_in(&plan)?;
        let listed: HashSet<&str> = listing.files.iter().map(|f| f.rel_path.as_str()).collect();
        let has_new = listing.files.iter().any(|f| !known.contains(&f.rel_path));
        let has_missing = known.iter().any(|p| {
            month_of(p)
                .is_some_and(|m| plan.months.contains_key(m) || plan.vanished.contains(&dir_key(m)))
                && !listed.contains(p.as_str())
        });
        if !has_new && !has_missing && rejected.is_empty() && !stale {
            // Nothing new: record the listing if the lock is free right now.
            let entries = self.dir_entries(&plan);
            let vanished = plan.vanished.clone();
            if locked {
                self.put_dirs(&entries, &vanished)?;
            } else {
                self.try_write_lock(|e| e.put_dirs(&entries, &vanished))?;
            }
            self.blocked.clear();
            report.seq = self.index.version()?.seq;
            return Ok(report);
        }

        let out = self.with_write_lock(|e| e.ingest_locked(full, report))?;
        Ok(out)
    }

    fn plan_listing(&self, full: bool, rejected: &[Rejected]) -> Result<Plan> {
        let (_, months) = month_dirs(&self.locs.project_dir)?;
        let recorded: BTreeMap<String, DirEntry> = self
            .index
            .dirs()?
            .into_iter()
            .map(|d| (d.path.clone(), d))
            .collect();
        let rejected_months: BTreeSet<String> = rejected
            .iter()
            .filter_map(|r| month_of(&r.path).map(str::to_string))
            .collect();
        let mut plan = Plan {
            months: BTreeMap::new(),
            vanished: Vec::new(),
        };
        let present: BTreeSet<String> = months.iter().map(|m| m.name.clone()).collect();
        for m in &months {
            let ns = mtime_ns(m.modified);
            let list = full
                || rejected_months.contains(&m.name)
                || match recorded.get(&dir_key(&m.name)) {
                    None => true,
                    Some(r) => {
                        let mtime_ms = (ns / 1_000_000).max(0) as u64;
                        r.mtime_ns != ns || r.listed_at_ms.saturating_sub(mtime_ms) < RACY_MS
                    }
                };
            if list {
                plan.months.insert(m.name.clone(), ns);
            }
        }
        for path in recorded.keys() {
            if let Some(m) = path.strip_prefix("ops/")
                && !present.contains(m)
            {
                plan.vanished.push(path.clone());
            }
        }
        for m in rejected_months {
            if !present.contains(&m) && !plan.vanished.contains(&dir_key(&m)) {
                plan.vanished.push(dir_key(&m));
            }
        }
        Ok(plan)
    }

    /// The stored paths in the directories `plan` covers (listed or vanished): every path the
    /// listing and the missing-file check compare with, without loading the whole project's.
    fn known_paths_in(&self, plan: &Plan) -> Result<HashSet<String>> {
        let dirs: Vec<String> = plan
            .months
            .keys()
            .map(|m| dir_key(m))
            .chain(plan.vanished.iter().cloned())
            .collect();
        Ok(self.index.known_paths_in(dirs.iter().map(String::as_str))?)
    }

    fn dir_entries(&self, plan: &Plan) -> Vec<DirEntry> {
        let now = system_now_ms();
        plan.months
            .iter()
            .map(|(m, ns)| DirEntry {
                path: dir_key(m),
                mtime_ns: *ns,
                listed_at_ms: now,
            })
            .collect()
    }

    fn put_dirs(&mut self, entries: &[DirEntry], vanished: &[String]) -> Result<()> {
        self.index.write(|ix: &Index| -> matyan_index::Result<()> {
            ix.put_dirs(entries)?;
            for v in vanished {
                ix.remove_dir(v)?;
            }
            Ok(())
        })?;
        Ok(())
    }

    /// Step 4 and 5 under `write.lock`. `full` is the caller's: a full listing (the safety net
    /// of step 6, `refresh_full`) must list every directory again here too, or a file it found
    /// in a directory whose mtime didn't change is never ingested.
    fn ingest_locked(&mut self, full: bool, mut report: RefreshReport) -> Result<RefreshReport> {
        // List again under the lock: the plan may be out of date.
        let rejected = self.index.rejected()?;
        let plan = self.plan_listing(full, &rejected)?;
        let months: Vec<&str> = plan.months.keys().map(String::as_str).collect();
        let listing = list_ops_months(&self.locs.project_dir, &months)?;
        let known = self.known_paths_in(&plan)?;
        let listed: HashSet<String> = listing.files.iter().map(|f| f.rel_path.clone()).collect();
        let temp_files = listing.temp_files.clone();
        let scan = scan_listing(listing, &known)?;
        changes::remove_temp_files(&temp_files)?;

        let mut bad: Vec<BadFile> = scan.invalid.iter().map(crate::error::bad_file).collect();
        for p in &known {
            let Some(m) = month_of(p) else { continue };
            let covered = plan.months.contains_key(m) || plan.vanished.contains(&dir_key(m));
            if covered && !listed.contains(p) {
                bad.push(BadFile {
                    path: p.clone(),
                    reason: "missing".into(),
                    detail: "an ingested change file was deleted; run `matyan doctor --fix` \
                             to restore it"
                        .into(),
                });
            }
        }
        // Rejected rows in directories not listed now stay as they were. A row outside any
        // month directory (a stray file such as `ops/x.json`, which only a rebuild finds) is
        // never listed, so it stays only while its file is there.
        for r in &rejected {
            let month = month_of(&r.path);
            let covered = month.is_some_and(|m| {
                plan.months.contains_key(m) || plan.vanished.contains(&dir_key(m))
            });
            if covered
                && known.contains(&r.path)
                && listed.contains(&r.path)
                && !bad.iter().any(|b| b.path == r.path)
            {
                // A known file that the sync's stat sweep, P-commit or a rebuild found changed
                // in place: the listing skips known names, so read it again. It stays blocked
                // until it is repaired (runtime.md section 17).
                match changes::read_change(&self.locs.project_dir, &r.path) {
                    Ok(Ok(_)) => {}
                    Ok(Err(f)) => bad.push(crate::error::bad_file(&f)),
                    Err(_) => bad.push(bad_from_row(r)),
                }
                continue;
            }
            let gone = month.is_none()
                && std::fs::symlink_metadata(fsutil::join_rel(&self.locs.project_dir, &r.path))
                    .is_err();
            if !covered && !gone && !bad.iter().any(|b| b.path == r.path) {
                bad.push(bad_from_row(r));
            }
        }

        let now = self.clock.now_ms();
        if !scan.changes.is_empty() {
            let items = ingest_items(&self.locs, &scan.changes);
            let r =
                self.index
                    .ingest_and_refold(&items, now, fold::fold_ticket, fold::fold_project)?;
            report.ingested = r.ingested.inserted.len();
            report.tickets = r.refolded.tickets.iter().map(|t| t.to_string()).collect();
            report.new_conflicts = r.refolded.new_conflicts.clone();
            for c in &scan.changes {
                let wall = c.record.change.hlc.wall_ms;
                if wall > now + SKEW_MS {
                    let mins = (wall - now) / 60_000;
                    self.warn(
                        "clock_skew",
                        Some(c.record.id.to_string()),
                        format!(
                            "change {} by {} is dated {mins} minutes ahead of this machine's \
                             clock",
                            c.record.id,
                            c.record.change.actor.id()
                        ),
                    );
                }
            }
        } else if !self.index.stale()?.is_empty() {
            let r = self
                .index
                .refold_stale(fold::fold_ticket, fold::fold_project)?;
            report.tickets = r.tickets.iter().map(|t| t.to_string()).collect();
            report.new_conflicts = r.new_conflicts.clone();
        }

        let rows: Vec<Rejected> = bad.iter().map(rejected_row).collect();
        self.index.replace_rejected(&rows)?;
        let entries = self.dir_entries(&plan);
        let vanished = plan.vanished.clone();
        self.put_dirs(&entries, &vanished)?;
        report.seq = self.index.version()?.seq;
        self.blocked = bad;
        if !self.blocked.is_empty() {
            return Err(Error::invalid_data(self.blocked.clone()));
        }
        Ok(report)
    }

    /// The data dir is gone (runtime.md section 17): recreate it, restore branch files from
    /// git and pending files from the index's copy of their bytes.
    pub(crate) fn restore_data_dir(&mut self) -> Result<()> {
        if self.locs.ops_dir().exists() {
            return Ok(());
        }
        self.locs.prepare_data_dir()?;
        if self.git.is_some() {
            let _ = std::fs::remove_file(self.locs.materialized_path());
            let _ = self.materialize_locked()?;
        }
        let mut restored = 0;
        for f in self.index.change_files()? {
            let path = fsutil::join_rel(&self.locs.project_dir, &f.path);
            if path.exists() {
                continue;
            }
            if let Some(bytes) = self.index.change_bytes(&f.id)? {
                changes::write_change(&self.locs.project_dir, &f.path, &bytes)?;
                restored += 1;
            }
        }
        if restored > 0 {
            self.warn(
                "restored",
                None,
                format!(
                    "the data dir {} was missing; recreated it and restored {restored} change \
                     files from the index",
                    self.locs.project_dir.display()
                ),
            );
        }
        Ok(())
    }

    /// The index `seq` and `epoch` right now (one query). Long-lived processes poll it to
    /// notice other processes' writes.
    pub fn version(&self) -> Result<matyan_index::IndexVersion> {
        Ok(self.index.version()?)
    }
}

/// `2026-12` for `ops/2026-12/<name>`.
pub(crate) fn month_of(rel_path: &str) -> Option<&str> {
    let rest = rel_path.strip_prefix("ops/")?;
    let (m, _) = rest.split_once('/')?;
    Some(m)
}
