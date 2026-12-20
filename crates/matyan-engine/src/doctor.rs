//! `matyan doctor` (cli.md section 6.20): every check, `--rebuild`, `--fix` and
//! `--quarantine`. It works on a blocked project: open it with
//! [`crate::OpenOptions::allow_blocked`].

use std::collections::HashSet;

use matyan_store::changes::{list_ops, validate_all, write_change};
use matyan_store::fsutil;
use serde::Serialize;

use crate::error::Result;
use crate::open::Engine;
use crate::settings::{self, ProjectSettings};

/// What to repair.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DoctorOptions {
    pub fix: bool,
    pub rebuild: bool,
    pub quarantine: bool,
}

/// A check's result level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

/// One check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub name: String,
    pub level: Level,
    pub message: String,
    pub details: Vec<String>,
}

/// The doctor's report (cli.md 6.20 JSON).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DoctorReport {
    pub checks: Vec<Check>,
    pub fixed: Vec<String>,
    pub quarantined: Vec<String>,
}

impl DoctorReport {
    /// The exit code of cli.md 6.20: 0 when nothing failed, 6 when `manifest`, `ops` or
    /// `incoming` failed, 1 otherwise.
    pub fn exit_code(&self) -> i32 {
        let failed: Vec<&str> = self
            .checks
            .iter()
            .filter(|c| c.level == Level::Fail)
            .map(|c| c.name.as_str())
            .collect();
        if failed.is_empty() {
            0
        } else if failed
            .iter()
            .any(|n| ["manifest", "ops", "incoming"].contains(n))
        {
            6
        } else {
            1
        }
    }
}

fn check(name: &str, level: Level, message: impl Into<String>, details: Vec<String>) -> Check {
    Check {
        name: name.into(),
        level,
        message: message.into(),
        details,
    }
}

impl Engine {
    /// Runs every check, after the repairs that `opts` asks for.
    pub fn doctor(&mut self, opts: DoctorOptions) -> Result<DoctorReport> {
        let mut fixed = Vec::new();
        let mut quarantined = Vec::new();
        // `--fix` first: it restores missing and invalid pending files from the index's copies
        // of their bytes, which a rebuild would drop.
        if opts.fix {
            fixed.extend(self.fix_git()?);
            fixed.extend(self.with_write_lock(|e| e.fix_locked())?);
        }
        if opts.rebuild {
            let r = self.with_write_lock(|e| e.rebuild_locked(true));
            match r {
                Ok(()) => fixed.push("index rebuilt from the change files".to_string()),
                Err(e) if e.code == crate::ErrorCode::InvalidData => fixed.push(
                    "index not rebuilt: invalid files remain (see ops); repair them with --fix \
                     or --quarantine, then rebuild"
                        .to_string(),
                ),
                Err(e) => return Err(e),
            }
        }
        if opts.quarantine {
            quarantined = self.with_write_lock(|e| e.quarantine_locked())?;
        }
        if opts.fix || opts.quarantine || opts.rebuild {
            let _ = self.refresh_full();
            if self.blocked.is_empty() && opts.fix && self.regenerate_views(true).is_ok() {
                fixed.push("views regenerated".to_string());
            }
        }

        let mut checks = Vec::new();
        let m = &self.manifest.manifest;
        checks.push(check(
            "manifest",
            Level::Ok,
            format!(
                "{} (project {}, prefix {}, data {})",
                self.locs.manifest_path.display(),
                m.project,
                m.prefix,
                m.data
            ),
            Vec::new(),
        ));

        // ops
        let scan = validate_all(&self.locs.project_dir)?;
        let committed = self.committed_paths().unwrap_or_default();
        let known = self.index.known_paths().unwrap_or_default();
        let on_disk: HashSet<String> = list_ops(&self.locs.project_dir)?
            .files
            .into_iter()
            .map(|f| f.rel_path)
            .collect();
        let mut details: Vec<String> = scan
            .invalid
            .iter()
            .map(|f| {
                let where_ = if committed.contains(&f.rel_path) {
                    "committed"
                } else if known.contains(&f.rel_path) {
                    "local only, a copy is in the index"
                } else {
                    "local only"
                };
                format!("{}: {}: {} ({where_})", f.rel_path, f.code(), f.detail)
            })
            .collect();
        let mut missing: Vec<&String> = known.iter().filter(|p| !on_disk.contains(*p)).collect();
        missing.sort();
        let lost_files = !missing.is_empty() || !scan.invalid.is_empty();
        for p in &missing {
            details.push(format!(
                "{p}: missing: the file was deleted (`--fix` restores it)"
            ));
        }
        let stale_tmp: Vec<String> = scan
            .stale_temp_files()
            .map(|t| t.rel_path.clone())
            .collect();
        let n_files = scan.changes.len();
        checks.push(if details.is_empty() {
            check(
                "ops",
                if stale_tmp.is_empty() {
                    Level::Ok
                } else {
                    Level::Warn
                },
                if stale_tmp.is_empty() {
                    format!("{n_files} change files, all valid")
                } else {
                    format!(
                        "{n_files} change files, all valid; {} stale temp files",
                        stale_tmp.len()
                    )
                },
                stale_tmp,
            )
        } else {
            check(
                "ops",
                Level::Fail,
                format!(
                    "{} bad change files of {}",
                    details.len(),
                    n_files + details.len()
                ),
                details,
            )
        });

        checks.push(self.incoming_check());

        checks.push(self.git_check());

        // index
        let meta = self.index.meta()?;
        let count = self.index.change_count()?;
        let level = if count as usize == n_files {
            Level::Ok
        } else {
            Level::Fail
        };
        checks.push(check(
            "index",
            level,
            format!(
                "schema {}, fold {}, {count} changes ingested for {n_files} valid files, seq {}",
                meta.schema_version, meta.fold_version, meta.seq
            ),
            if level == Level::Fail && lost_files {
                // A rebuild would drop the index's copies of the missing or invalid files.
                vec![
                    "run `matyan doctor --fix` first (see ops), then `matyan doctor --rebuild` \
                     if the counts still differ"
                        .into(),
                ]
            } else if level == Level::Fail {
                vec!["run `matyan doctor --rebuild`".into()]
            } else {
                Vec::new()
            },
        ));

        // views
        let dir = self.locs.views_dir.clone();
        let generated = crate::views::Generated::load(&dir);
        let mut differ = Vec::new();
        for (id, rec) in &generated.views {
            let path = crate::views::view_path(&dir, id);
            if let Ok(bytes) = std::fs::read(&path) {
                let h = matyan_core::canonical::sha256_hex(&bytes);
                if h != rec.hash && Some(&h) != rec.prev.as_ref() {
                    differ.push(format!("{id}.md has an edit that was not ingested"));
                }
            }
        }
        checks.push(if !dir.exists() {
            check(
                "views",
                Level::Warn,
                "the views directory is missing",
                Vec::new(),
            )
        } else if differ.is_empty() {
            check(
                "views",
                Level::Ok,
                format!("{} views in {}", generated.views.len(), dir.display()),
                Vec::new(),
            )
        } else {
            check(
                "views",
                Level::Warn,
                format!("{} views differ from what was generated", differ.len()),
                differ,
            )
        });

        // clock
        let now = self.clock.now_ms();
        let ahead: Vec<String> = scan
            .changes
            .iter()
            .filter(|c| c.record.change.hlc.wall_ms > now + 600_000)
            .map(|c| {
                format!(
                    "{} by {} is {} minutes ahead",
                    c.rel_path,
                    c.record.change.actor.id(),
                    (c.record.change.hlc.wall_ms - now) / 60_000
                )
            })
            .collect();
        checks.push(if ahead.is_empty() {
            check(
                "clock",
                Level::Ok,
                "no change is dated in the future",
                Vec::new(),
            )
        } else {
            check(
                "clock",
                Level::Warn,
                format!(
                    "{} changes are dated more than 10 minutes ahead of this clock",
                    ahead.len()
                ),
                ahead,
            )
        });

        // config
        let s = ProjectSettings::from_project(&self.index.get_project()?);
        let (fail, warn) = settings::check_settings(&s);
        checks.push(if !fail.is_empty() {
            check(
                "config",
                Level::Fail,
                "the project settings have problems",
                fail,
            )
        } else if !warn.is_empty() {
            check("config", Level::Warn, "the project settings work", warn)
        } else {
            check(
                "config",
                Level::Ok,
                format!(
                    "{} statuses, default {}, lease {} s",
                    s.statuses.len(),
                    s.default_status,
                    s.lease_s
                ),
                Vec::new(),
            )
        });

        checks.push(if self.trusted {
            check("trust", Level::Ok, "trusted on this machine", Vec::new())
        } else {
            check(
                "trust",
                Level::Warn,
                "not trusted on this machine; run `matyan trust`",
                Vec::new(),
            )
        });

        let open = self
            .index
            .conflicts(&matyan_index::ConflictQuery::default())
            .map(|c| c.len())
            .unwrap_or(0);
        checks.push(check(
            "conflicts",
            Level::Ok,
            format!("{open} unresolved conflicts"),
            Vec::new(),
        ));

        Ok(DoctorReport {
            checks,
            fixed,
            quarantined,
        })
    }

    fn git_check(&self) -> Check {
        let Some(g) = &self.git else {
            return check("git", Level::Ok, "not used (dir: data)", Vec::new());
        };
        let mut details = Vec::new();
        let mut level = Level::Ok;
        let version = g.git.version().to_string();
        match g.tip() {
            Ok(Some(tip)) => {
                let m = crate::gitmode::read_materialized(&self.locs);
                if m.as_ref() != Some(&tip) {
                    level = Level::Warn;
                    details.push(format!(
                        "the data dir holds {} but the branch is at {tip}; the next open or \
                         sync materializes it",
                        m.map(|m| m.to_string()).unwrap_or_else(|| "nothing".into())
                    ));
                }
            }
            Ok(None) if g.is_repo_mode() => {
                level = Level::Warn;
                details.push(format!(
                    "the data repo has no branch {} yet; the first sync creates it",
                    g.branch
                ));
            }
            Ok(None) => {
                level = Level::Fail;
                details.push(format!("the data branch {} does not exist", g.branch));
            }
            Err(e) => {
                level = Level::Fail;
                details.push(e.message.clone());
            }
        }
        if g.repo.is_some() {
            let (l, d) = self.git_data_checks();
            if l == Level::Fail || (l == Level::Warn && level == Level::Ok) {
                level = l;
            }
            details.extend(d);
            if let Some(err) = crate::sync::LastFetch::load(&self.locs.last_fetch_path()).error {
                if level == Level::Ok {
                    level = Level::Warn;
                }
                details.push(format!(
                    "the last fetch failed ({}): {}",
                    err.kind, err.message
                ));
            }
        }
        if let Some(repo) = &g.repo
            && !g.is_repo_mode()
            && let Ok(w) = repo.worktrees_on_branch(&g.branch)
            && !w.is_empty()
        {
            level = Level::Fail;
            for p in w {
                details.push(format!(
                    "the data branch {} is checked out at {}; switch that worktree to another \
                     branch",
                    g.branch,
                    p.display()
                ));
            }
        }
        check(
            "git",
            level,
            format!(
                "git {version}; branch {}; remote {}",
                g.branch,
                g.remote.as_deref().unwrap_or("none")
            ),
            details,
        )
    }

    /// `--fix` under the write lock: recreate the data dir, restore missing or changed files
    /// from git (committed) or from the index's bytes (pending), remove stale temp files. A
    /// valid change file is never changed.
    fn fix_locked(&mut self) -> Result<Vec<String>> {
        let mut fixed = Vec::new();
        if !self.locs.ops_dir().exists() {
            self.locs.prepare_data_dir()?;
            fixed.push("recreated the data dir".into());
        }
        if self.git.is_some() && self.needs_materialize() {
            let n = self.materialize_locked()?;
            if n > 0 {
                fixed.push(format!("restored {n} committed files from the data branch"));
            }
        }
        let scan = validate_all(&self.locs.project_dir)?;
        let invalid: HashSet<String> = scan.invalid.iter().map(|f| f.rel_path.clone()).collect();
        for f in self.index.change_files()? {
            let path = fsutil::join_rel(&self.locs.project_dir, &f.path);
            let missing = !path.exists();
            if !missing && !invalid.contains(&f.path) {
                continue;
            }
            let Some(bytes) = self.index.change_bytes(&f.id)? else {
                continue;
            };
            if !missing {
                std::fs::remove_file(&path)
                    .map_err(|e| crate::error::io_error("remove", &path, e))?;
            }
            write_change(&self.locs.project_dir, &f.path, &bytes)?;
            fixed.push(format!(
                "{} {} from the index",
                if missing { "restored" } else { "rewrote" },
                f.path
            ));
        }
        let removed = matyan_store::changes::remove_temp_files(&scan.temp_files)?;
        if removed > 0 {
            fixed.push(format!("removed {removed} stale temp files"));
        }
        Ok(fixed)
    }

    /// `--quarantine` under the write lock: moves invalid files that are neither committed nor
    /// in the index to `<state dir>/quarantine/`.
    fn quarantine_locked(&mut self) -> Result<Vec<String>> {
        let scan = validate_all(&self.locs.project_dir)?;
        let committed = self.committed_paths().unwrap_or_default();
        let known = self.index.known_paths()?;
        let qdir = self.locs.quarantine_dir();
        let mut moved = Vec::new();
        for f in &scan.invalid {
            if committed.contains(&f.rel_path) || known.contains(&f.rel_path) {
                continue;
            }
            let from = fsutil::join_rel(&self.locs.project_dir, &f.rel_path);
            let to = qdir.join(f.rel_path.replace('/', "_"));
            std::fs::create_dir_all(&qdir)
                .map_err(|e| crate::error::io_error("create", &qdir, e))?;
            std::fs::rename(&from, &to).map_err(|e| crate::error::io_error("move", &from, e))?;
            moved.push(f.rel_path.clone());
        }
        Ok(moved)
    }
}
