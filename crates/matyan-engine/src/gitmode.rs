//! Branch mode on one machine (runtime.md sections 9 and 12): discovery of the git common dir,
//! the data branch created with plumbing, and P-reconcile, which materializes the branch's op
//! files into the data dir. Sync (P-commit, fetch, P-gate, P-merge, push) is milestone M3; the
//! `committed` flags it needs are kept from the start.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use matyan_git::{BranchSource, Git, GitError, ObjectId, Repo, RepoOptions, branch_ref};
use matyan_store::changes::{WriteOutcome, check_change_bytes, write_change};
use matyan_store::{Locations, Settings, fsutil};

use crate::error::{BadFile, Error, Result};
use crate::open::Engine;

/// The git side of a `branch:` project.
pub(crate) struct GitBackend {
    pub git: Git,
    /// `<G>`.
    pub common_dir: PathBuf,
    pub branch: String,
    pub repo: Option<Repo>,
    /// The remote of runtime.md section 9.2, if any.
    pub remote: Option<String>,
}

/// What `init` found or created.
pub(crate) struct InitOutcome {
    pub adopted: bool,
    pub changes: u64,
    pub note: String,
}

/// A git handle if git (2.31 or later) can be run.
pub(crate) fn try_git(exe: &Path) -> Option<Git> {
    Git::new(exe).ok()
}

fn git_error(e: GitError) -> Error {
    match &e {
        GitError::TooOld { .. } | GitError::UnknownVersion { .. } | GitError::Spawn { .. } => {
            Error::arg(format!("{e}; branch mode needs git"))
        }
        _ => Error::internal(format!("git: {e}")),
    }
}

impl GitBackend {
    /// Runtime.md section 3 step 4: `git rev-parse` must succeed in the manifest's directory.
    pub fn discover(exe: &Path, manifest_dir: &Path, branch: &str) -> Result<GitBackend> {
        let git = Git::new(exe).map_err(git_error)?;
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
        Ok(GitBackend {
            git,
            common_dir,
            branch: branch.to_string(),
            repo: None,
            remote: None,
        })
    }

    /// Opens the repository handle (hooks disabled through `<lock dir>/no-hooks`) and chooses
    /// the remote.
    pub fn open_repo(
        &mut self,
        locs: &Locations,
        settings: &Settings,
        interactive: bool,
    ) -> Result<()> {
        std::fs::create_dir_all(&locs.lock_dir)
            .map_err(|e| crate::error::io_error("create", &locs.lock_dir, e))?;
        let opts = RepoOptions::new(locs.lock_dir.join("no-hooks"))
            .machine(settings.machine.clone())
            .interactive(interactive)
            .network_timeout(settings.sync_timeout);
        let repo = Repo::open(&self.git, &self.common_dir, opts).map_err(git_error)?;
        let choice = repo.choose_remote(&self.branch).map_err(git_error)?;
        self.remote = choice.remote;
        self.repo = Some(repo);
        Ok(())
    }

    fn repo(&self) -> &Repo {
        self.repo.as_ref().expect("open_repo was called")
    }

    /// The branch tip.
    pub fn tip(&self) -> Result<Option<ObjectId>> {
        self.repo()
            .resolve_ref(&branch_ref(&self.branch))
            .map_err(git_error)
    }

    /// `init` steps 3–4 (runtime.md section 12), under `write.lock`: use the branch, else the
    /// remote's, else a new root commit; then materialize it.
    pub fn init_branch(&self, locs: &Locations, project: &str) -> Result<InitOutcome> {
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

    /// Makes sure the branch exists (a fresh clone gets it from the tracking ref, or an empty
    /// root commit). Returns where it came from.
    pub fn ensure_branch(&self, project: &str) -> Result<BranchSource> {
        Ok(self
            .repo()
            .ensure_data_branch(
                &self.branch,
                self.remote.as_deref(),
                &format!("matyan: init project {project}"),
            )
            .map_err(git_error)?
            .source)
    }

    /// P-reconcile (runtime.md section 9.4) under `write.lock`: writes every op file of the
    /// tip that the data dir lacks, validating each blob with its path. Anything but an
    /// addition, an invalid blob, or a different existing file blocks the project. Returns the
    /// project-relative paths of the files the tip adds since `materialized`.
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
                    detail: format!("data branch changed outside Matyan ({})", r.reason),
                })
                .collect();
            return Err(Error::invalid_data(files));
        }
        let ids: Vec<ObjectId> = changes.additions.iter().map(|a| a.blob.clone()).collect();
        let mut written = Vec::new();
        let mut bad = Vec::new();
        for (blob, add) in repo.blobs(&ids).zip(&changes.additions) {
            let blob = blob.map_err(git_error)?;
            let rel = add.path.as_str();
            match check_change_bytes(rel, blob.data) {
                Err(f) => bad.push(crate::error::bad_file(&f)),
                Ok(loaded) => match write_change(&locs.project_dir, rel, &loaded.bytes) {
                    Ok(WriteOutcome::Written | WriteOutcome::AlreadyPresent) => {
                        written.push(rel.to_string())
                    }
                    Err(matyan_store::Error::ChangeCollision { .. }) => bad.push(BadFile {
                        path: rel.to_string(),
                        reason: "modified".into(),
                        detail: "the file in the data dir differs from the data branch".into(),
                    }),
                    Err(e) => return Err(e.into()),
                },
            }
        }
        if !bad.is_empty() {
            return Err(Error::invalid_data(bad));
        }
        fsutil::write_atomic(&locs.materialized_path(), format!("{tip}\n").as_bytes())?;
        Ok(written)
    }

    /// The project-relative paths of the op files on the branch tip (the committed ones).
    pub fn committed_paths(&self, _locs: &Locations) -> Result<HashSet<String>> {
        let Some(tip) = self.tip()? else {
            return Ok(HashSet::new());
        };
        Ok(self
            .repo()
            .list_tree(&tip)
            .map_err(git_error)?
            .into_iter()
            .filter(|e| matyan_git::is_op_path(&e.path))
            .map(|e| e.path)
            .collect())
    }
}

/// The commit in `<lock dir>/materialized`, if any.
pub(crate) fn read_materialized(locs: &Locations) -> Option<ObjectId> {
    std::fs::read_to_string(locs.materialized_path())
        .ok()
        .and_then(|s| ObjectId::parse(s.trim()).ok())
}

impl Engine {
    /// A branch-mode project whose data dir was never materialized here (a fresh clone, a new
    /// worktree's first open) or was deleted.
    pub(crate) fn needs_materialize(&self) -> bool {
        self.git.is_some()
            && (read_materialized(&self.locs).is_none() || !self.locs.ops_dir().exists())
    }

    /// The first-connection steps of runtime.md section 12 for a fresh clone, under
    /// `write.lock`: the data branch from `B`, the tracking ref or a new root commit; the data
    /// dir; P-reconcile. Returns the number of files written.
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
        if source == BranchSource::Created {
            self.warn(
                "data_branch",
                None,
                "no data branch found locally; created an empty one. Run matyan sync to fetch \
                 the remote's data.",
            );
        }
        Ok(written.len())
    }

    /// After files from git were ingested: mark them committed.
    pub(crate) fn mark_committed(&mut self, paths: &[String]) -> Result<()> {
        if !paths.is_empty() {
            self.index.set_committed_paths(paths.iter(), true)?;
        }
        Ok(())
    }

    /// The remote, in branch mode.
    pub fn remote(&self) -> Option<&str> {
        self.git.as_ref().and_then(|g| g.remote.as_deref())
    }

    /// The data branch, in branch mode.
    pub fn data_branch(&self) -> Option<&str> {
        self.git.as_ref().map(|g| g.branch.as_str())
    }

    /// Whether this project syncs through git (branch or repo mode).
    pub fn has_git(&self) -> bool {
        self.git.is_some()
    }
}
