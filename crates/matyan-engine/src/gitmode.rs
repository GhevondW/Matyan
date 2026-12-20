//! The git side of the two git modes (runtime.md sections 9 and 12): discovery of the git
//! common dir (`branch:`), the bare clone of a data repo (`repo:`), the data branch created
//! with plumbing, and P-reconcile, which materializes the branch's op files into the data dir.
//! Sync (P-commit, fetch, P-gate, P-merge, push) is in `sync.rs`.
//!
//! In branch mode the branch root is the project dir. In repo mode the branch root is the data
//! dir, which holds one directory per project; this project's op files are at
//! `<tree prefix>/ops/...` in the tree, where the tree prefix is the manifest's `#<path>`.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use matyan_git::{
    BranchSource, BranchStatus, Git, GitError, ObjectId, Repo, RepoOptions, branch_ref,
    split_op_path,
};
use matyan_store::changes::{WriteOutcome, check_change_bytes, write_change};
use matyan_store::{Locations, Lock, LockOptions, Settings, fsutil};

use crate::error::{BadFile, Error, ErrorCode, Result};
use crate::open::Engine;

/// The git side of a `branch:` or `repo:` project.
pub(crate) struct GitBackend {
    pub git: Git,
    /// `<G>` in branch mode, the bare clone `$MATYAN_HOME/repos/<h>/git` in repo mode.
    pub git_dir: PathBuf,
    pub branch: String,
    pub repo: Option<Repo>,
    /// The remote of runtime.md section 9.2, if any.
    pub remote: Option<String>,
    /// Branch mode: several remotes and none configured for the branch or named `origin`.
    pub remote_ambiguous: bool,
    /// Repo mode: the data repo's URL as written in the manifest.
    pub url: Option<String>,
    /// This project's directory inside the data branch, `/`-separated; empty for the root
    /// (always in branch mode).
    pub tree_prefix: String,
    /// The last status computed, keyed by (`tip`, tracking ref) (runtime.md section 11).
    pub status_cache: Option<StatusCacheEntry>,
    /// Branch mode: the top level of the worktree that holds the manifest, where git runs, so
    /// a relative local remote URL resolves as it does for the user's git.
    pub work_dir: Option<PathBuf>,
}

/// A cached [`BranchStatus`] for one (`tip`, `T`) pair.
pub(crate) struct StatusCacheEntry {
    pub key: (Option<ObjectId>, Option<ObjectId>),
    pub status: BranchStatus,
}

/// What `init` found or created.
pub(crate) struct InitOutcome {
    pub adopted: bool,
    pub changes: u64,
    pub note: String,
}

/// A git handle with extra environment variables, if git (2.31 or later) can be run.
pub(crate) fn build_git(
    exe: &Path,
    env: &[(OsString, OsString)],
) -> std::result::Result<Git, GitError> {
    let mut b = Git::builder(exe);
    for (k, v) in env {
        b = b.env(k, v);
    }
    b.build()
}

/// A git handle if git (2.31 or later) can be run.
pub(crate) fn try_git(exe: &Path, env: &[(OsString, OsString)]) -> Option<Git> {
    build_git(exe, env).ok()
}

pub(crate) fn git_error(e: GitError) -> Error {
    match &e {
        GitError::TooOld { .. } | GitError::UnknownVersion { .. } | GitError::Spawn { .. } => {
            Error::arg(format!("{e}; branch and repo modes need git"))
        }
        // Incoming data that would destroy op files is invalid remote data (R2), not a bug.
        GitError::UnsafeMerge(m) => Error::new(ErrorCode::RemoteInvalid, m.clone()).with_hint(
            "ask the human to run `matyan doctor`; the remote must be fixed with a normal commit",
        ),
        _ => Error::internal(format!("git: {e}")),
    }
}

/// The tree prefix of a repo-mode `#<path>`: its segments without `.` and empty ones.
pub(crate) fn tree_prefix_of(path: &str) -> String {
    path.split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// Whether the project-directory part of an op path (the `dir` of [`split_op_path`]) is one
/// that may be joined onto the data dir: the root, or segments that are not empty and don't
/// start with `.`. A crafted tree can hold `..` entries (git accepts them unless fsck is on),
/// and joining one would write outside the data dir; readers and P-commit ignore dot
/// segments, so no valid data uses them.
pub(crate) fn safe_project_dir(dir: &str) -> bool {
    dir.is_empty() || dir.split('/').all(|s| !s.is_empty() && !s.starts_with('.'))
}

/// The detail of a `bad_path` refusal by [`safe_project_dir`].
pub(crate) const UNSAFE_DIR_DETAIL: &str =
    "the project directory has an empty segment, or one starting with `.` (such as `..`)";

impl GitBackend {
    /// Branch mode, runtime.md section 3 step 4: `git rev-parse` must succeed in the manifest's
    /// directory.
    pub fn discover(
        exe: &Path,
        env: &[(OsString, OsString)],
        manifest_dir: &Path,
        branch: &str,
    ) -> Result<GitBackend> {
        let git = build_git(exe, env).map_err(git_error)?;
        let common_dir = match git.common_dir(manifest_dir) {
            Ok(g) => g,
            Err(GitError::NotARepository { .. }) => {
                return Err(Error::arg(format!(
                    "{} keeps its data on the branch `{branch}`, which needs a git repository, \
                     but {} is not inside one; run `git init` there, or change `data` to \
                     `dir:<path>`",
                    manifest_dir.join(".matyan.toml").display(),
                    manifest_dir.display()
                )));
            }
            Err(e) => return Err(git_error(e)),
        };
        let common_dir = fsutil::canonicalize(&common_dir)?;
        let work_dir = git
            .show_toplevel(manifest_dir)
            .ok()
            .flatten()
            .or_else(|| Some(manifest_dir.to_path_buf()));
        Ok(GitBackend {
            work_dir,
            git,
            git_dir: common_dir,
            branch: branch.to_string(),
            repo: None,
            remote: None,
            remote_ambiguous: false,
            url: None,
            tree_prefix: String::new(),
            status_cache: None,
        })
    }

    /// Repo mode (runtime.md sections 2 and 12): the bare clone lives at `locs.git_dir`. The
    /// branch is read from the clone's `HEAD` by [`GitBackend::open_repo`].
    pub fn data_repo(
        exe: &Path,
        env: &[(OsString, OsString)],
        locs: &Locations,
        url: &str,
        path: &str,
    ) -> Result<GitBackend> {
        let tree_prefix = tree_prefix_of(path);
        if tree_prefix.split('/').any(|s| s == "ops") {
            // An op path is any path with an `ops` segment (runtime.md section 9.3): the
            // project's `.gitattributes` would be an invalid op file, and its change files
            // would be split at the wrong `ops`, so they would never be committed.
            return Err(Error::arg(format!(
                "repo:{url}#{path}: the project path has an `ops` segment, which the data repo \
                 reserves for change files; choose another directory name"
            )));
        }
        let git = build_git(exe, env).map_err(git_error)?;
        let git_dir = locs
            .git_dir
            .clone()
            .ok_or_else(|| Error::internal("repo mode without a git dir"))?;
        Ok(GitBackend {
            git,
            git_dir,
            branch: String::new(),
            repo: None,
            remote: Some("origin".into()),
            remote_ambiguous: false,
            url: Some(url.to_string()),
            tree_prefix,
            status_cache: None,
            work_dir: None,
        })
    }

    /// Whether this is repo mode.
    pub fn is_repo_mode(&self) -> bool {
        self.url.is_some()
    }

    fn repo_options(
        &self,
        locs: &Locations,
        settings: &Settings,
        interactive: bool,
    ) -> RepoOptions {
        RepoOptions::new(locs.lock_dir.join("no-hooks"))
            .machine(settings.machine.clone())
            .interactive(interactive)
            .network_timeout(settings.sync_timeout)
            .work_dir(self.work_dir.clone())
    }

    /// Opens the repository handle (hooks disabled through `<lock dir>/no-hooks`) and chooses
    /// the remote and branch. In repo mode a missing bare clone is made first, under the data
    /// repo's `write.lock` (runtime.md section 12, repo mode steps 1–2); that needs the
    /// network, and a failure is `E_SYNC` with git's message.
    pub fn open_repo(
        &mut self,
        locs: &Locations,
        settings: &Settings,
        interactive: bool,
        lock: &LockOptions,
    ) -> Result<()> {
        std::fs::create_dir_all(&locs.lock_dir)
            .map_err(|e| crate::error::io_error("create", &locs.lock_dir, e))?;
        let opts = self.repo_options(locs, settings, interactive);
        if let Some(url) = self.url.clone() {
            let repo = if self.git_dir.join("HEAD").exists() {
                Repo::open(&self.git, &self.git_dir, opts).map_err(git_error)?
            } else {
                let _lock = Lock::acquire(&locs.write_lock_path(), lock)?;
                if self.git_dir.join("HEAD").exists() {
                    Repo::open(&self.git, &self.git_dir, opts).map_err(git_error)?
                } else {
                    let repo = self
                        .git
                        .clone_bare(&url, &self.git_dir, opts)
                        .map_err(|e| clone_error(&url, e))?;
                    if let Some(b) = repo.head_branch().map_err(git_error)? {
                        // The tracking ref, as the S3 fetch makes it. An empty remote has no
                        // branch yet; the first push creates it.
                        match repo.fetch_branch("origin", &b) {
                            Ok(_) => {}
                            Err(e) => return Err(clone_error(&url, e)),
                        }
                    }
                    repo
                }
            };
            self.branch = repo.head_branch().map_err(git_error)?.ok_or_else(|| {
                Error::internal(format!(
                    "the data repo clone {} has a detached HEAD",
                    self.git_dir.display()
                ))
            })?;
            self.repo = Some(repo);
            return Ok(());
        }
        let repo = Repo::open(&self.git, &self.git_dir, opts).map_err(git_error)?;
        let choice = repo.choose_remote(&self.branch).map_err(git_error)?;
        self.remote = choice.remote;
        self.remote_ambiguous = choice.ambiguous;
        self.repo = Some(repo);
        Ok(())
    }

    pub fn repo(&self) -> &Repo {
        self.repo.as_ref().expect("open_repo was called")
    }

    /// `refs/heads/<b>`.
    pub fn branch_ref(&self) -> String {
        branch_ref(&self.branch)
    }

    /// The branch tip.
    pub fn tip(&self) -> Result<Option<ObjectId>> {
        self.repo()
            .resolve_ref(&self.branch_ref())
            .map_err(git_error)
    }

    /// This project's path relative to its project dir, for a tree path of this project.
    pub fn project_rel<'a>(&self, tree_path: &'a str) -> Option<&'a str> {
        let (dir, rel) = split_op_path(tree_path)?;
        (dir == self.tree_prefix).then_some(rel)
    }

    /// The tree path of a path relative to this project's dir.
    pub fn tree_path(&self, rel: &str) -> String {
        if self.tree_prefix.is_empty() {
            rel.to_string()
        } else {
            format!("{}/{rel}", self.tree_prefix)
        }
    }

    /// `init` steps 3–4 (runtime.md section 12), under `write.lock`. Branch mode: use the
    /// branch, else the remote's, else a new root commit. Repo mode: commit
    /// `<p>/.gitattributes` if the branch lacks `<p>/`. Then materialize.
    pub fn init_branch(&self, locs: &Locations, project: &str) -> Result<InitOutcome> {
        if self.is_repo_mode() {
            return self.init_repo_project(locs, project);
        }
        let db = self
            .repo()
            .ensure_data_branch(
                &self.branch,
                self.remote.as_deref(),
                &format!("matyan: init project {project}"),
            )
            .map_err(git_error)?;
        locs.prepare_data_dir()?;
        let written = self.reconcile(locs)?;
        let note = match db.source {
            BranchSource::Existing => format!("existing branch, {} changes", written.len()),
            BranchSource::FromRemote => format!(
                "adopted from {}/{}, {} changes",
                self.remote.as_deref().unwrap_or("origin"),
                self.branch,
                written.len()
            ),
            BranchSource::Created => "new, empty".to_string(),
        };
        Ok(InitOutcome {
            adopted: db.source != BranchSource::Created,
            changes: written.len() as u64,
            note,
        })
    }

    /// Repo mode, `init` step 3: `<p>/.gitattributes` when the branch lacks `<p>/` (with no
    /// parent when the branch doesn't exist yet), then P-reconcile into `data/`.
    fn init_repo_project(&self, locs: &Locations, project: &str) -> Result<InitOutcome> {
        let repo = self.repo();
        let tip = self.tip()?;
        let has_dir = match &tip {
            None => false,
            Some(_) if self.tree_prefix.is_empty() => true,
            Some(t) => repo
                .command(["cat-file", "-e", &format!("{t}:{}", self.tree_prefix)])
                .output()
                .map_err(git_error)?
                .success(),
        };
        if !has_dir {
            let attrs = self.tree_path(matyan_git::ATTRIBUTES_FILE);
            let blob = repo
                .hash_bytes(matyan_git::ATTRIBUTES_CONTENT, true)
                .map_err(git_error)?;
            let out = repo
                .commit_records(&matyan_git::CommitRequest {
                    branch: &self.branch,
                    index_file: &locs.data_index_path(),
                    parent: tip.as_ref(),
                    records: &[matyan_git::IndexRecord::file(attrs, blob)],
                    message: &format!("matyan: init project {project}"),
                })
                .map_err(git_error)?;
            if let matyan_git::CommitOutcome::RefMoved { .. } = out {
                return Err(Error::internal(
                    "the data branch moved while the project was being added; run init again",
                ));
            }
        }
        locs.prepare_data_dir()?;
        self.reconcile(locs)?;
        let changes = matyan_store::changes::list_ops(&locs.project_dir)?
            .files
            .len() as u64;
        let remote = format!("origin/{}", self.branch);
        let note = if has_dir {
            format!("adopted from {remote}, {changes} changes")
        } else if tip.is_some() {
            format!("new project in the data repo ({remote})")
        } else {
            "new, empty data repo".to_string()
        };
        Ok(InitOutcome {
            adopted: has_dir,
            changes,
            note,
        })
    }

    /// Makes sure the branch exists (branch mode: a fresh clone gets it from the tracking ref,
    /// or an empty root commit). Returns where it came from; `None` in repo mode when the data
    /// repo has no branch yet (only `init` and sync create it there).
    pub fn ensure_branch(&self, project: &str) -> Result<Option<BranchSource>> {
        if self.is_repo_mode() {
            return Ok(self.tip()?.map(|_| BranchSource::Existing));
        }
        Ok(Some(
            self.repo()
                .ensure_data_branch(
                    &self.branch,
                    self.remote.as_deref(),
                    &format!("matyan: init project {project}"),
                )
                .map_err(git_error)?
                .source,
        ))
    }

    /// P-reconcile (runtime.md section 9.4) under `write.lock`: writes every op file of the
    /// tip that the data dir lacks, validating each blob with its project-relative path. In
    /// repo mode that covers every project of the data repo. Anything but an addition, an
    /// invalid blob, or a different existing file blocks the project. Returns the tree paths
    /// of the files the tip adds since `materialized`.
    pub fn reconcile(&self, locs: &Locations) -> Result<Vec<String>> {
        let Some(tip) = self.tip()? else {
            return Ok(Vec::new());
        };
        let m = read_materialized(locs);
        if m.as_ref() == Some(&tip) {
            return Ok(Vec::new());
        }
        let repo = self.repo();
        let changes = repo.changes(m.as_ref(), &tip).map_err(git_error)?;
        if !changes.is_clean() {
            let files = changes
                .rejected
                .iter()
                .map(|r| BadFile {
                    path: r.path.clone(),
                    reason: r.reason.as_str().replace(' ', "_"),
                    detail: format!(
                        "data branch changed outside Matyan ({}); restore the branch tip with \
                         `git update-ref {} {}` and run `matyan doctor`",
                        r.reason,
                        self.branch_ref(),
                        m.as_ref()
                            .map(ToString::to_string)
                            .unwrap_or_else(|| "<the last good commit>".into())
                    ),
                })
                .collect();
            return Err(Error::invalid_data(files));
        }
        let ids: Vec<ObjectId> = changes.additions.iter().map(|a| a.blob.clone()).collect();
        let mut written = Vec::new();
        let mut bad = Vec::new();
        for (blob, add) in repo.blobs(&ids).zip(&changes.additions) {
            let blob = blob.map_err(git_error)?;
            let Some((dir, rel)) = split_op_path(&add.path) else {
                continue;
            };
            if !safe_project_dir(dir) {
                bad.push(BadFile {
                    path: add.path.clone(),
                    reason: "bad_path".into(),
                    detail: UNSAFE_DIR_DETAIL.into(),
                });
                continue;
            }
            // Tree-derived: the checked join refuses anything that could leave the data dir.
            let project_dir = fsutil::join_rel_checked(&locs.data_dir, dir)?;
            match check_change_bytes(rel, blob.data) {
                Err(f) => bad.push(BadFile {
                    path: add.path.clone(),
                    ..crate::error::bad_file(&f)
                }),
                Ok(loaded) => match write_change(&project_dir, rel, &loaded.bytes) {
                    Ok(WriteOutcome::Written | WriteOutcome::AlreadyPresent) => {
                        written.push(add.path.clone())
                    }
                    Err(matyan_store::Error::ChangeCollision { .. }) => bad.push(BadFile {
                        path: add.path.clone(),
                        reason: "modified".into(),
                        detail: "the file in the data dir differs from the data branch; run \
                                 `matyan doctor --fix` to restore it"
                            .into(),
                    }),
                    Err(e) => return Err(e.into()),
                },
            }
        }
        if !bad.is_empty() {
            return Err(Error::invalid_data(bad));
        }
        write_materialized(locs, &tip)?;
        Ok(written)
    }

    /// The project-relative paths of this project's op files on the branch tip (the committed
    /// ones).
    pub fn committed_paths(&self, _locs: &Locations) -> Result<HashSet<String>> {
        let Some(tip) = self.tip()? else {
            return Ok(HashSet::new());
        };
        Ok(self
            .repo()
            .list_tree(&tip)
            .map_err(git_error)?
            .into_iter()
            .filter_map(|e| self.project_rel(&e.path).map(str::to_string))
            .collect())
    }
}

/// A failed bare clone (or its first fetch): `E_SYNC` with git's message.
fn clone_error(url: &str, e: GitError) -> Error {
    let kind = e.remote_failure().as_str();
    let tail = e.stderr_tail(5);
    Error::new(
        ErrorCode::Sync,
        format!(
            "cannot clone the data repo {url} ({kind}){}",
            if tail.is_empty() {
                format!(": {e}")
            } else {
                format!(": {tail}")
            }
        ),
    )
    .with_hint(
        "check the URL and your access to it; the first open of a repo: project needs the network",
    )
}

/// The commit in `<lock dir>/materialized`, if any.
pub(crate) fn read_materialized(locs: &Locations) -> Option<ObjectId> {
    std::fs::read_to_string(locs.materialized_path())
        .ok()
        .and_then(|s| ObjectId::parse(s.trim()).ok())
}

/// Writes `<lock dir>/materialized`.
pub(crate) fn write_materialized(locs: &Locations, commit: &ObjectId) -> Result<()> {
    fsutil::write_atomic(&locs.materialized_path(), format!("{commit}\n").as_bytes())?;
    Ok(())
}

impl Engine {
    /// A git-mode project whose data dir was never materialized here (a fresh clone, a new
    /// worktree's first open), was deleted, or lags the branch tip (a crash during a sync's
    /// materialization; runtime.md section 16).
    pub(crate) fn needs_materialize(&self) -> bool {
        let Some(g) = &self.git else {
            return false;
        };
        if !self.locs.ops_dir().exists() {
            return true;
        }
        let m = read_materialized(&self.locs);
        match g.tip() {
            Ok(Some(t)) => m.as_ref() != Some(&t),
            // Branch mode creates the branch; repo mode waits for init or a sync.
            Ok(None) => !g.is_repo_mode(),
            Err(_) => m.is_none(),
        }
    }

    /// The first-connection steps of runtime.md section 12 for a fresh clone, under
    /// `write.lock`: the data branch from `B`, the tracking ref or a new root commit (branch
    /// mode); the data dir; P-reconcile. Returns the number of files written.
    pub(crate) fn materialize_locked(&mut self) -> Result<usize> {
        let Some(git) = &self.git else {
            return Ok(0);
        };
        if !self.locs.ops_dir().exists() {
            // A deleted data dir: start over from the branch (runtime.md section 17).
            let _ = std::fs::remove_file(self.locs.materialized_path());
        }
        let source = git.ensure_branch(&self.locs.project)?;
        self.locs.prepare_data_dir()?;
        let written = git.reconcile(&self.locs)?;
        if source == Some(BranchSource::Created) {
            self.warn(
                "data_branch",
                None,
                "no data branch found locally; created an empty one. Run matyan sync to fetch \
                 the remote's data.",
            );
        }
        Ok(written.len())
    }

    /// After files from git were ingested: mark them committed (project-relative paths).
    pub(crate) fn mark_committed(&mut self, paths: &[String]) -> Result<()> {
        if !paths.is_empty() {
            self.index.set_committed_paths(paths.iter(), true)?;
        }
        Ok(())
    }

    /// The remote, in branch and repo mode.
    pub fn remote(&self) -> Option<&str> {
        self.git.as_ref().and_then(|g| g.remote.as_deref())
    }

    /// The data branch, in branch and repo mode.
    pub fn data_branch(&self) -> Option<&str> {
        self.git.as_ref().map(|g| g.branch.as_str())
    }

    /// Whether this project syncs through git (branch or repo mode).
    pub fn has_git(&self) -> bool {
        self.git.is_some()
    }
}
