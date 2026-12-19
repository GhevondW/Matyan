//! Where a project's files live on this machine (runtime.md section 2).
//!
//! | Mode | Git dir | Data dir (project dir) | Lock dir | State dir |
//! |---|---|---|---|---|
//! | `branch:<b>` | `<G>` | `<G>/matyan/data/` (the project dir itself) | `<G>/matyan/state/` | `<G>/matyan/state/` |
//! | `repo:<url>#<p>` | `<home>/repos/<h>/git/` (bare) | `<home>/repos/<h>/data/` (project dir `data/<p>`) | `<home>/repos/<h>/` | `<home>/repos/<h>/state/<project>/` |
//! | `dir:<p>` | none | `<manifest dir>/<p>/` | `<manifest dir>/.matyan/state/` | `<manifest dir>/.matyan/state/` |
//!
//! `<G>` is the code repo's git common dir (`git rev-parse --path-format=absolute
//! --git-common-dir`); the caller passes it, because this crate never runs git. `<home>` is
//! `MATYAN_HOME` or `~/.matyan` ([`crate::Env::matyan_home`]). `<h>` is [`repo_key`].
//! Views are per worktree: `<manifest dir>/.matyan/views/`.

use std::path::{Path, PathBuf};

use matyan_core::canonical::sha256_hex;
use matyan_core::layout::OPS_DIR;

use crate::error::{Error, Result};
use crate::fsutil::{self, FileStatus};
use crate::lock::{SYNC_LOCK, VIEWS_LOCK, WRITE_LOCK};
use crate::manifest::{DataLocation, ManifestFile};

/// The per-worktree directory next to the manifest.
pub const LOCAL_DIR: &str = ".matyan";
/// The content of `.matyan/.gitignore`: hide the whole directory from git.
pub const GITIGNORE: &str = "*\n";
/// The content of the data dir's `.gitattributes`: never convert line endings, because change
/// files must stay byte-exact.
pub const GITATTRIBUTES: &str = "* -text\n";

/// The three kinds of data location.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DataKind {
    Branch,
    Repo,
    Dir,
}

/// Every path of one project on this machine. Build it with [`Locations::resolve`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locations {
    /// The manifest file (canonical).
    pub manifest_path: PathBuf,
    /// The directory of the manifest.
    pub manifest_dir: PathBuf,
    /// The project ID from the manifest.
    pub project: String,
    /// The manifest's data location.
    pub data: DataLocation,
    /// The git repository that stores the data: `<G>` in branch mode, the bare clone in repo
    /// mode, none in dir mode.
    pub git_dir: Option<PathBuf>,
    /// The directory of plain files that holds the project directories.
    pub data_dir: PathBuf,
    /// The project directory, where `ops/` lives (format.md section 3).
    pub project_dir: PathBuf,
    /// The lock dir: `write.lock`, `sync.lock` and their owner records, `data.index`,
    /// `materialized`, `last_fetch`. Shared by all projects of one data repo in repo mode.
    pub lock_dir: PathBuf,
    /// The state dir: `index.sqlite`, `replica.json`.
    pub state_dir: PathBuf,
    /// `<manifest dir>/.matyan/`.
    pub local_dir: PathBuf,
    /// `<manifest dir>/.matyan/views/`.
    pub views_dir: PathBuf,
    /// Repo mode only: `<home>/repos/<h>/`.
    pub repo_dir: Option<PathBuf>,
}

/// The first 12 hex characters of SHA-256 over the URL exactly as written in the manifest: the
/// name of a data repo's directory under `<home>/repos/`.
pub fn repo_key(url: &str) -> String {
    sha256_hex(url.as_bytes())[..12].to_string()
}

impl Locations {
    /// Resolves the paths of the project of `manifest`.
    ///
    /// `matyan_home` is the global directory. `git_common_dir` is needed in branch mode (else
    /// [`Error::GitRepoRequired`]) and ignored otherwise; pass it absolute (a relative one is
    /// taken relative to the manifest's directory). No directory is created.
    pub fn resolve(
        manifest: &ManifestFile,
        matyan_home: &Path,
        git_common_dir: Option<&Path>,
    ) -> Result<Locations> {
        let manifest_dir = manifest.dir().to_path_buf();
        let local_dir = manifest_dir.join(LOCAL_DIR);
        let project = manifest.manifest.project.clone();
        let data = manifest.manifest.data.clone();
        let mut locs = Locations {
            manifest_path: manifest.path.clone(),
            views_dir: local_dir.join("views"),
            local_dir,
            manifest_dir,
            project,
            data: data.clone(),
            git_dir: None,
            data_dir: PathBuf::new(),
            project_dir: PathBuf::new(),
            lock_dir: PathBuf::new(),
            state_dir: PathBuf::new(),
            repo_dir: None,
        };
        match &data {
            DataLocation::Branch { name } => {
                let g = git_common_dir.ok_or_else(|| Error::GitRepoRequired {
                    manifest: manifest.path.clone(),
                    branch: name.clone(),
                })?;
                let g = fsutil::canonical_or_absolute(&locs.manifest_dir.join(g))?;
                let matyan = g.join("matyan");
                locs.data_dir = matyan.join("data");
                locs.project_dir = locs.data_dir.clone();
                locs.lock_dir = matyan.join("state");
                locs.state_dir = locs.lock_dir.clone();
                locs.git_dir = Some(g);
            }
            DataLocation::Repo { url, path } => {
                let repo = matyan_home.join("repos").join(repo_key(url));
                locs.git_dir = Some(repo.join("git"));
                locs.data_dir = repo.join("data");
                locs.project_dir = fsutil::join_rel(&locs.data_dir, path);
                locs.lock_dir = repo.clone();
                locs.state_dir = repo.join("state").join(&locs.project);
                locs.repo_dir = Some(repo);
            }
            DataLocation::Dir { path } => {
                locs.data_dir = fsutil::join_rel(&locs.manifest_dir, path);
                locs.project_dir = locs.data_dir.clone();
                locs.lock_dir = locs.local_dir.join("state");
                locs.state_dir = locs.lock_dir.clone();
            }
        }
        Ok(locs)
    }

    /// Branch, repo or dir.
    pub fn kind(&self) -> DataKind {
        match self.data {
            DataLocation::Branch { .. } => DataKind::Branch,
            DataLocation::Repo { .. } => DataKind::Repo,
            DataLocation::Dir { .. } => DataKind::Dir,
        }
    }

    /// The location key that trust and the index's `meta.location` use (runtime.md section 13):
    /// `branch:<G>#<b>`, `repo:<url>#<p>` or `dir:<canonical data dir>`. Every worktree of a
    /// repo gets the same key.
    pub fn location_key(&self) -> String {
        match &self.data {
            DataLocation::Branch { name } => {
                let g = self.git_dir.as_deref().unwrap_or(Path::new(""));
                format!("branch:{}#{name}", fsutil::path_string(g))
            }
            DataLocation::Repo { url, path } => format!("repo:{url}#{path}"),
            DataLocation::Dir { .. } => {
                let dir = fsutil::canonical_or_absolute(&self.data_dir)
                    .unwrap_or_else(|_| self.data_dir.clone());
                format!("dir:{}", fsutil::path_string(&dir))
            }
        }
    }

    /// `<project dir>/ops/`.
    pub fn ops_dir(&self) -> PathBuf {
        self.project_dir.join(OPS_DIR)
    }

    /// `<lock dir>/write.lock`.
    pub fn write_lock_path(&self) -> PathBuf {
        self.lock_dir.join(WRITE_LOCK)
    }

    /// `<lock dir>/sync.lock`.
    pub fn sync_lock_path(&self) -> PathBuf {
        self.lock_dir.join(SYNC_LOCK)
    }

    /// `<manifest dir>/.matyan/views.lock`.
    pub fn views_lock_path(&self) -> PathBuf {
        self.local_dir.join(VIEWS_LOCK)
    }

    /// `<state dir>/replica.json`.
    pub fn replica_path(&self) -> PathBuf {
        self.state_dir.join(crate::replica::REPLICA_FILE)
    }

    /// `<state dir>/index.sqlite`.
    pub fn index_path(&self) -> PathBuf {
        self.state_dir.join("index.sqlite")
    }

    /// `<state dir>/quarantine/`, used only by `matyan doctor --quarantine`.
    pub fn quarantine_dir(&self) -> PathBuf {
        self.state_dir.join("quarantine")
    }

    /// `<lock dir>/last_fetch`.
    pub fn last_fetch_path(&self) -> PathBuf {
        self.lock_dir.join("last_fetch")
    }

    /// `<lock dir>/data.index`: the private git index (runtime.md section 9.4).
    pub fn data_index_path(&self) -> PathBuf {
        self.lock_dir.join("data.index")
    }

    /// `<lock dir>/materialized`: the commit whose files are in the data dir.
    pub fn materialized_path(&self) -> PathBuf {
        self.lock_dir.join("materialized")
    }

    /// `<manifest dir>/.matyan/views/.generated.json` (format.md section 12).
    pub fn generated_views_path(&self) -> PathBuf {
        self.views_dir.join(".generated.json")
    }

    /// Creates the local directories: the lock dir, the state dir, `.matyan/` with its
    /// `.gitignore` (`*`), and `.matyan/views/`. Idempotent; never overwrites an existing
    /// `.gitignore`. Doesn't touch the data dir (see [`Locations::prepare_data_dir`]).
    pub fn prepare_local(&self) -> Result<()> {
        fsutil::create_dir_all(&self.lock_dir)?;
        fsutil::create_dir_all(&self.state_dir)?;
        ensure_local_dir(&self.manifest_dir)?;
        fsutil::create_dir_all(&self.views_dir)
    }

    /// Creates the project dir and its `ops/`. In dir mode it also writes the data dir's
    /// `.gitattributes` (`* -text`) if it is missing (runtime.md section 12); in branch and repo
    /// mode that file is committed through git and not written here (section 9.3).
    pub fn prepare_data_dir(&self) -> Result<()> {
        fsutil::create_dir_durable(&self.ops_dir())?;
        if self.kind() == DataKind::Dir {
            write_gitattributes(&self.data_dir)?;
        }
        Ok(())
    }
}

/// Creates `<manifest dir>/.matyan/` and its `.gitignore` containing `*`, if missing.
pub fn ensure_local_dir(manifest_dir: &Path) -> Result<FileStatus> {
    let local = manifest_dir.join(LOCAL_DIR);
    fsutil::create_dir_all(&local)?;
    fsutil::ensure_file(&local.join(".gitignore"), GITIGNORE.as_bytes())
}

/// Writes `<dir>/.gitattributes` containing `* -text` if the file is missing. An existing file is
/// never overwritten ([`FileStatus::KeptExisting`]): it may belong to the user.
pub fn write_gitattributes(dir: &Path) -> Result<FileStatus> {
    fsutil::create_dir_all(dir)?;
    fsutil::ensure_file(&dir.join(".gitattributes"), GITATTRIBUTES.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{MANIFEST_FILE_NAME, Manifest};
    use std::fs;

    struct Fixture {
        _root: tempfile::TempDir,
        root: PathBuf,
        home: PathBuf,
    }

    fn fixture() -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let canonical = fsutil::canonicalize(root.path()).unwrap();
        Fixture {
            home: canonical.join("home"),
            root: canonical,
            _root: root,
        }
    }

    fn manifest_in(dir: &Path, data: &str) -> ManifestFile {
        fs::create_dir_all(dir).unwrap();
        let path = dir.join(MANIFEST_FILE_NAME);
        Manifest::new("web", "wb", DataLocation::parse(data).unwrap())
            .unwrap()
            .write(&path)
            .unwrap();
        ManifestFile::load(&path).unwrap()
    }

    #[test]
    fn branch_mode_lives_in_the_git_common_dir() {
        let f = fixture();
        let code = f.root.join("code");
        let m = manifest_in(&code, "branch:matyan-data");
        let g = code.join(".git");
        fs::create_dir_all(&g).unwrap();

        let locs = Locations::resolve(&m, &f.home, Some(&g)).unwrap();
        assert_eq!(locs.kind(), DataKind::Branch);
        assert_eq!(locs.git_dir.as_deref(), Some(g.as_path()));
        assert_eq!(locs.data_dir, g.join("matyan").join("data"));
        assert_eq!(locs.project_dir, locs.data_dir);
        assert_eq!(locs.lock_dir, g.join("matyan").join("state"));
        assert_eq!(locs.state_dir, locs.lock_dir);
        assert_eq!(locs.views_dir, code.join(".matyan").join("views"));
        assert_eq!(locs.write_lock_path(), locs.lock_dir.join("write.lock"));
        assert_eq!(
            locs.views_lock_path(),
            code.join(".matyan").join("views.lock")
        );
        assert_eq!(
            locs.location_key(),
            format!("branch:{}#matyan-data", g.display())
        );

        let err = Locations::resolve(&m, &f.home, None).unwrap_err();
        assert!(matches!(err, Error::GitRepoRequired { .. }), "{err}");
    }

    #[test]
    fn worktrees_of_one_repo_share_state_but_not_views() {
        let f = fixture();
        let g = f.root.join("main/.git");
        fs::create_dir_all(&g).unwrap();
        let main = manifest_in(&f.root.join("main"), "branch:matyan-data");
        let wt = manifest_in(&f.root.join("wt"), "branch:matyan-data");
        let a = Locations::resolve(&main, &f.home, Some(&g)).unwrap();
        let b = Locations::resolve(&wt, &f.home, Some(&g)).unwrap();
        assert_eq!(a.state_dir, b.state_dir);
        assert_eq!(a.location_key(), b.location_key());
        assert_ne!(a.views_dir, b.views_dir);
    }

    #[test]
    fn repo_mode_lives_in_matyan_home() {
        let f = fixture();
        let url = "git@github.com:me/data.git";
        let m = manifest_in(&f.root.join("code"), &format!("repo:{url}#projects/web"));
        let locs = Locations::resolve(&m, &f.home, None).unwrap();
        let h = &sha256_hex(url.as_bytes())[..12];
        assert_eq!(repo_key(url), h);
        let repo = f.home.join("repos").join(h);
        assert_eq!(locs.kind(), DataKind::Repo);
        assert_eq!(locs.repo_dir.as_deref(), Some(repo.as_path()));
        assert_eq!(locs.git_dir, Some(repo.join("git")));
        assert_eq!(locs.data_dir, repo.join("data"));
        assert_eq!(
            locs.project_dir,
            repo.join("data").join("projects").join("web")
        );
        assert_eq!(locs.lock_dir, repo);
        assert_eq!(locs.state_dir, repo.join("state").join("web"));
        assert_eq!(locs.location_key(), format!("repo:{url}#projects/web"));

        let root = manifest_in(&f.root.join("other"), &format!("repo:{url}#."));
        let root_locs = Locations::resolve(&root, &f.home, None).unwrap();
        assert_eq!(root_locs.project_dir, repo.join("data"));
        assert_eq!(root_locs.lock_dir, locs.lock_dir);
    }

    #[test]
    fn dir_mode_lives_next_to_the_manifest() {
        let f = fixture();
        let code = f.root.join("code");
        let m = manifest_in(&code, "dir:tracker");
        let locs = Locations::resolve(&m, &f.home, None).unwrap();
        assert_eq!(locs.kind(), DataKind::Dir);
        assert_eq!(locs.git_dir, None);
        assert_eq!(locs.data_dir, code.join("tracker"));
        assert_eq!(locs.project_dir, code.join("tracker"));
        assert_eq!(locs.lock_dir, code.join(".matyan").join("state"));
        assert_eq!(locs.state_dir, locs.lock_dir);
        assert_eq!(locs.ops_dir(), code.join("tracker").join("ops"));

        locs.prepare_local().unwrap();
        locs.prepare_data_dir().unwrap();
        assert_eq!(
            fs::read_to_string(code.join(".matyan/.gitignore")).unwrap(),
            "*\n"
        );
        assert!(locs.views_dir.is_dir());
        assert!(locs.state_dir.is_dir());
        assert!(locs.ops_dir().is_dir());
        assert_eq!(
            fs::read_to_string(code.join("tracker/.gitattributes")).unwrap(),
            "* -text\n"
        );
        assert_eq!(
            locs.location_key(),
            format!("dir:{}", code.join("tracker").display())
        );
        // Idempotent.
        locs.prepare_local().unwrap();
        locs.prepare_data_dir().unwrap();
    }

    #[test]
    fn prepare_data_dir_keeps_a_users_gitattributes() {
        let f = fixture();
        let code = f.root.join("code");
        let m = manifest_in(&code, "dir:.");
        fs::write(code.join(".gitattributes"), "*.png binary\n").unwrap();
        let locs = Locations::resolve(&m, &f.home, None).unwrap();
        locs.prepare_data_dir().unwrap();
        assert_eq!(
            fs::read_to_string(code.join(".gitattributes")).unwrap(),
            "*.png binary\n"
        );
        assert_eq!(
            write_gitattributes(&code).unwrap(),
            FileStatus::KeptExisting
        );
    }

    #[test]
    fn branch_mode_does_not_write_gitattributes() {
        let f = fixture();
        let g = f.root.join("code/.git");
        fs::create_dir_all(&g).unwrap();
        let m = manifest_in(&f.root.join("code"), "branch:matyan-data");
        let locs = Locations::resolve(&m, &f.home, Some(&g)).unwrap();
        locs.prepare_local().unwrap();
        locs.prepare_data_dir().unwrap();
        assert!(locs.ops_dir().is_dir());
        assert!(!locs.data_dir.join(".gitattributes").exists());
    }
}
