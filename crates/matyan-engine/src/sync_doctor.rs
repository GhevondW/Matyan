//! The sync side of `matyan doctor` (cli.md 6.20; runtime.md sections 16–17): the last refused
//! fetch (`incoming`), the data branch against the data dir (changed outside Matyan, committed
//! files that are missing or differ), stale git ref locks, and the `--fix` repairs that git
//! makes possible: committed files rewritten from git, stale ref locks removed.

use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use matyan_git::{DirMismatch, ObjectId, split_op_path, tracking_ref};
use matyan_store::changes::{check_change_bytes, write_change};
use matyan_store::{Lock, fsutil};

use crate::doctor::{Check, Level};
use crate::error::Result;
use crate::gitmode::{UNSAFE_DIR_DETAIL, git_error, read_materialized, safe_project_dir};
use crate::open::Engine;
use crate::sync::LastFetch;

const STALE_REF_LOCK: Duration = Duration::from_secs(60);

fn check(name: &str, level: Level, message: impl Into<String>, details: Vec<String>) -> Check {
    Check {
        name: name.into(),
        level,
        message: message.into(),
        details,
    }
}

impl Engine {
    /// `incoming`: the last fetch whose data the gate refused, if not merged since.
    pub(crate) fn incoming_check(&self) -> Check {
        if self.git.is_none() {
            return check(
                "incoming",
                Level::Ok,
                "not used (dir: data has no sync)",
                Vec::new(),
            );
        }
        let lf = LastFetch::load(&self.locs.last_fetch_path());
        let Some(r) = lf.refused else {
            return check(
                "incoming",
                Level::Ok,
                "no refused fetch recorded",
                Vec::new(),
            );
        };
        let mut details: Vec<String> = r
            .files
            .iter()
            .map(|f| {
                if f.detail.is_empty() {
                    format!("{}: {}", f.path, f.reason)
                } else {
                    format!("{}: {}: {}", f.path, f.reason, f.detail)
                }
            })
            .collect();
        details.push(format!(
            "look at commit {} of {}/{}; fix the remote with a normal commit that deletes or \
             restores these files (the gate judges the net diff), then run `matyan sync`",
            r.commit, r.remote, r.branch
        ));
        check(
            "incoming",
            Level::Fail,
            format!(
                "the fetch of {} refused {} bad paths from {}/{}; nothing was merged and local \
                 data is unchanged",
                r.at,
                r.files.len(),
                r.remote,
                r.branch
            ),
            details,
        )
    }

    /// The data branch against the data dir: changed outside Matyan since `materialized`,
    /// committed files that are missing or differ, stale ref locks.
    pub(crate) fn git_data_checks(&self) -> (Level, Vec<String>) {
        let mut level = Level::Ok;
        let mut details = Vec::new();
        let Some(g) = &self.git else {
            return (level, details);
        };
        let repo = g.repo();
        let Ok(Some(tip)) = g.tip() else {
            return (level, details);
        };
        let m = read_materialized(&self.locs);
        if let Ok(ch) = repo.changes(m.as_ref(), &tip)
            && !ch.is_clean()
        {
            level = Level::Fail;
            for r in &ch.rejected {
                details.push(format!(
                    "{}: {}: the data branch {} changed outside Matyan",
                    r.path, r.reason, g.branch
                ));
            }
            details.push(match &m {
                Some(m) => format!(
                    "restore the branch tip with `git update-ref {} {m}` (the last commit Matyan \
                     materialized), switch away from the branch if it is checked out, then run \
                     `matyan doctor` again",
                    g.branch_ref()
                ),
                None => {
                    "restore the data branch from the remote, then run `matyan doctor` again".into()
                }
            });
        }
        let base = m.clone().unwrap_or_else(|| tip.clone());
        match repo.compare_with_dir(&base, &self.locs.data_dir) {
            Ok(mismatches) if !mismatches.is_empty() => {
                level = Level::Fail;
                for (path, what) in mismatches {
                    let what = match what {
                        DirMismatch::Missing => "missing",
                        DirMismatch::NotAFile => "not a regular file",
                        DirMismatch::Differs { .. } => "changed",
                    };
                    details.push(format!(
                        "{path}: {what} in the data dir (`--fix` restores it from git)"
                    ));
                }
            }
            Ok(_) => {}
            Err(e) => {
                level = Level::Fail;
                details.push(format!("cannot compare the data dir with git: {e}"));
            }
        }
        for lock in self.stale_ref_locks() {
            if level == Level::Ok {
                level = Level::Warn;
            }
            details.push(format!(
                "stale git ref lock {} left by a killed git (`--fix` removes it)",
                lock.display()
            ));
        }
        (level, details)
    }

    /// Ref lock files of the data branch and its tracking ref older than 60 s.
    fn stale_ref_locks(&self) -> Vec<std::path::PathBuf> {
        let Some(g) = &self.git else {
            return Vec::new();
        };
        let mut refs = vec![g.branch_ref()];
        if let Some(r) = &g.remote {
            refs.push(tracking_ref(r, &g.branch));
        }
        refs.iter()
            .filter_map(|r| {
                let mut p = g.git_dir.clone();
                for seg in r.split('/') {
                    p.push(seg);
                }
                let mut name = p.file_name()?.to_os_string();
                name.push(".lock");
                p.set_file_name(name);
                let age = std::fs::metadata(&p)
                    .ok()?
                    .modified()
                    .ok()
                    .and_then(|t| SystemTime::now().duration_since(t).ok())
                    .unwrap_or_default();
                (age >= STALE_REF_LOCK).then_some(p)
            })
            .collect()
    }

    /// `--fix`, the git part: stale ref locks (under `sync.lock` and `write.lock`, if no sync
    /// is running), and committed files restored from git.
    pub(crate) fn fix_git(&mut self) -> Result<Vec<String>> {
        let mut fixed = Vec::new();
        if self.git.is_none() {
            return Ok(fixed);
        }
        if !self.stale_ref_locks().is_empty() {
            let options = self.lock_options();
            if let Some(_sync) = Lock::try_acquire(&self.locs.sync_lock_path(), &options)? {
                let removed = self.with_write_lock(|e| {
                    let g = e.git.as_ref().expect("git mode");
                    let mut refs = vec![g.branch_ref()];
                    if let Some(r) = &g.remote {
                        refs.push(tracking_ref(r, &g.branch));
                    }
                    let names: Vec<&str> = refs.iter().map(String::as_str).collect();
                    g.repo()
                        .remove_stale_ref_locks(&names, STALE_REF_LOCK)
                        .map_err(git_error)
                })?;
                for p in removed {
                    fixed.push(format!("removed the stale git ref lock {}", p.display()));
                }
            }
        }
        fixed.extend(self.with_write_lock(|e| e.restore_committed_from_git())?);
        Ok(fixed)
    }

    /// Rewrites every committed op file that is missing or differs in the data dir from its
    /// blob, after validating it. A directory in a file's place is left alone and reported.
    fn restore_committed_from_git(&mut self) -> Result<Vec<String>> {
        let mut fixed = Vec::new();
        let Some(g) = &self.git else {
            return Ok(fixed);
        };
        let repo = g.repo();
        let Some(tip) = g.tip()? else {
            return Ok(fixed);
        };
        let base = read_materialized(&self.locs).unwrap_or(tip);
        let mismatches = repo
            .compare_with_dir(&base, &self.locs.data_dir)
            .map_err(git_error)?;
        if mismatches.is_empty() {
            return Ok(fixed);
        }
        let blobs: HashMap<String, ObjectId> = repo
            .list_tree(&base)
            .map_err(git_error)?
            .into_iter()
            .map(|e| (e.path, e.id))
            .collect();
        let mut restored_ours = Vec::new();
        for (path, what) in mismatches {
            let Some(id) = blobs.get(&path) else {
                continue;
            };
            let Some((dir, rel)) = split_op_path(&path) else {
                continue;
            };
            if !safe_project_dir(dir) {
                fixed.push(format!(
                    "{path}: not restored, {}; fix the data branch",
                    UNSAFE_DIR_DETAIL
                ));
                continue;
            }
            let bytes = repo.read_blob(id).map_err(git_error)?;
            if check_change_bytes(rel, bytes.clone()).is_err() {
                fixed.push(format!(
                    "{path}: not restored, the committed blob is invalid too; fix the data branch"
                ));
                continue;
            }
            // Tree-derived paths: the checked join refuses anything that could leave the data dir.
            let abs = fsutil::join_rel_checked(&self.locs.data_dir, &path)?;
            if !matches!(what, DirMismatch::Missing) {
                let meta = std::fs::symlink_metadata(&abs)
                    .map_err(|e| crate::error::io_error("stat", &abs, e))?;
                if meta.is_dir() {
                    fixed.push(format!(
                        "{path}: not restored, a directory is in its place; remove it and run \
                         `matyan doctor --fix` again"
                    ));
                    continue;
                }
                std::fs::remove_file(&abs)
                    .map_err(|e| crate::error::io_error("remove", &abs, e))?;
            }
            let project_dir = fsutil::join_rel_checked(&self.locs.data_dir, dir)?;
            write_change(&project_dir, rel, &bytes)?;
            if dir == g.tree_prefix {
                restored_ours.push(rel.to_string());
            }
            fixed.push(format!("restored {path} from git"));
        }
        for rel in restored_ours {
            let abs = fsutil::join_rel(&self.locs.project_dir, &rel);
            let mtime = std::fs::metadata(&abs)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos() as i64);
            self.index.set_mtime_ns(&rel, mtime)?;
        }
        Ok(fixed)
    }
}
