//! Opening and initializing a project (runtime.md sections 2–4, 12 and 13).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use matyan_core::{Actor, ReplicaId};
use matyan_index::{Index, IndexError, IndexStatus, LeaseRule};
use matyan_store::lock::LockWait;
use matyan_store::manifest::{DEFAULT_BRANCH, MANIFEST_FILE_NAME};
use matyan_store::{
    DataLocation, Env, Locations, Lock, LockOptions, Manifest, ManifestFile, Settings, TrustHow,
    discover, fsutil, trust,
};
use serde::Serialize;

use crate::actor;
use crate::clock::{SharedClock, system_clock};
use crate::error::{Error, ErrorCode, Result};
use crate::fold;
use crate::gitmode::GitBackend;
use crate::ids::RandomSource;

/// A callback for lock waits: called once the wait passes 2 seconds, then about once a second
/// (the CLI prints [`LockWait::message`] to stderr).
pub type LockWaitFn = Box<dyn FnMut(&LockWait) + Send>;

/// How to open a project.
pub struct OpenOptions {
    /// Where discovery starts (the working directory, or the CLI's `-C`).
    pub cwd: PathBuf,
    /// A manifest to use instead of discovery (the CLI's `--project`, resolved). When `None`,
    /// `env.matyan_manifest` and then a walk up from `cwd` are used.
    pub manifest: Option<PathBuf>,
    /// The environment (`MATYAN_HOME`, `MATYAN_MACHINE`, ...).
    pub env: Env,
    /// `MATYAN_GIT`, else `git`.
    pub git_exe: PathBuf,
    /// The actor to write as. `None`: from `actor_env` as the CLI derives it (cli.md section
    /// 2), else the human of [`Settings`].
    pub actor: Option<Actor>,
    /// `MATYAN_AGENT`, `CLAUDECODE`, `MATYAN_SESSION`, `MATYAN_MODEL`, for the CLI's actor.
    pub actor_env: Option<crate::actor::ActorEnv>,
    /// The model a `resume --model` recorded for the CLI session.
    pub recorded_model: Option<String>,
    /// The clock for HLCs and leases.
    pub clock: SharedClock,
    /// A long-lived process (MCP server, TUI): full listing at start and every 60 s.
    pub long_lived: bool,
    /// Open even when the data is invalid (for `matyan doctor`). Operations still fail with
    /// `E_INVALID_DATA` until the data is fixed.
    pub allow_blocked: bool,
    /// Ingest and regenerate the views of the manifest's worktree.
    pub views: bool,
    /// Called while waiting for the write lock.
    pub lock_wait: Option<LockWaitFn>,
    /// The command recorded in lock owner records (`matyan claim`); `None` uses the process
    /// arguments.
    pub command: Option<String>,
    /// Randomness for new ticket IDs (tests replace it).
    pub random: Option<RandomSource>,
    /// Run git interactively (a human CLI on a terminal).
    pub git_interactive: bool,
    /// Extra environment variables for every git command (tests isolate git from the user's
    /// configuration with `HOME` and `GIT_CONFIG_GLOBAL`).
    pub git_env: Vec<(std::ffi::OsString, std::ffi::OsString)>,
}

impl OpenOptions {
    /// Options from the process environment, starting discovery at `cwd`.
    pub fn from_process(cwd: impl Into<PathBuf>) -> Self {
        OpenOptions {
            cwd: cwd.into(),
            manifest: None,
            env: Env::from_process(),
            git_exe: std::env::var_os("MATYAN_GIT")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("git")),
            actor: None,
            actor_env: None,
            recorded_model: None,
            clock: system_clock(),
            long_lived: false,
            allow_blocked: false,
            views: true,
            lock_wait: None,
            command: None,
            random: None,
            git_interactive: false,
            git_env: Vec::new(),
        }
    }

    /// Options with a given environment (tests), starting at `cwd`.
    pub fn with_env(cwd: impl Into<PathBuf>, env: Env) -> Self {
        OpenOptions {
            env,
            ..OpenOptions::from_process(cwd)
        }
    }
}

/// How to create a project (`matyan init`, cli.md section 6.1).
#[derive(Debug, Clone, Default)]
pub struct InitOptions {
    /// The project ID; default: the manifest directory's name, cleaned.
    pub project: Option<String>,
    /// The ticket prefix; default: the first two letters or digits of the project ID.
    pub prefix: Option<String>,
    /// `branch:<b>`, `repo:<url>#<p>` or `dir:<p>`; default `branch:matyan-data` inside a git
    /// work tree, required outside one.
    pub data: Option<String>,
    /// Where `.matyan.toml` goes; default the work tree's root, or `cwd` outside git.
    pub dir: Option<PathBuf>,
}

/// What `init` did (cli.md section 6.1 JSON).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InitReport {
    pub project: String,
    pub prefix: String,
    pub manifest: String,
    pub data: String,
    /// The data already existed (an existing data branch) and was adopted.
    pub adopted: bool,
    /// Changes found in adopted data.
    pub changes: u64,
    pub remote: Option<String>,
    /// A short note on where the data is (`new, empty`, `adopted from origin/matyan-data`).
    pub data_note: String,
}

/// A warning collected during an operation, shown as a notice (`clock_skew`, `replica`,
/// `view`, `view_rejected`, `remote_ambiguous`, ...).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Warning {
    pub kind: String,
    pub subject: Option<String>,
    pub message: String,
}

/// An open project. See the crate documentation for the API map.
pub struct Engine {
    pub(crate) home: PathBuf,
    pub(crate) settings: Settings,
    pub(crate) manifest: ManifestFile,
    pub(crate) locs: Locations,
    pub(crate) index: Index,
    pub(crate) clock: SharedClock,
    pub(crate) actor: Actor,
    pub(crate) trusted: bool,
    pub(crate) replica: Option<ReplicaId>,
    pub(crate) git: Option<GitBackend>,
    pub(crate) write_lock: Option<Lock>,
    pub(crate) lock_depth: u32,
    pub(crate) lock_wait: Option<LockWaitFn>,
    pub(crate) command: Option<String>,
    pub(crate) long_lived: bool,
    pub(crate) last_full_listing: Option<Instant>,
    pub(crate) epoch: String,
    pub(crate) blocked: Vec<crate::error::BadFile>,
    pub(crate) warnings: Vec<Warning>,
    pub(crate) view_reports: Vec<crate::viewedit::ViewReport>,
    pub(crate) lease_rule: LeaseRule,
    pub(crate) views_enabled: bool,
    pub(crate) views_seq: Option<(String, u64)>,
    pub(crate) random: RandomSource,
    pub(crate) op_depth: u32,
    pub(crate) git_interactive: bool,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("project", &self.locs.project)
            .field("manifest", &self.locs.manifest_path)
            .field("actor", &self.actor.id())
            .finish_non_exhaustive()
    }
}

impl Engine {
    /// Opens the project found from `opts` (runtime.md section 3), sets up branch-mode data on
    /// first connection, opens the index (rebuilding it if needed) and refreshes. Fails with
    /// `E_INVALID_DATA` when the data is invalid, unless [`OpenOptions::allow_blocked`].
    pub fn open(opts: OpenOptions) -> Result<Engine> {
        let start = opts.manifest.as_deref();
        let manifest = match start {
            Some(path) => {
                if !path.is_file() {
                    return Err(Error::new(
                        ErrorCode::NoProject,
                        format!("{} is not a manifest file", path.display()),
                    ));
                }
                ManifestFile::load(path)?
            }
            None => discover(&opts.cwd, opts.env.matyan_manifest.as_deref())?,
        };
        Self::open_manifest(manifest, opts)
    }

    fn open_manifest(manifest: ManifestFile, mut opts: OpenOptions) -> Result<Engine> {
        let home = opts.env.matyan_home()?;
        let settings = Settings::load(&home, &opts.env)?;
        let mut backend = match &manifest.manifest.data {
            DataLocation::Dir { .. } | DataLocation::Repo { .. } => None,
            DataLocation::Branch { name } => Some(GitBackend::discover(
                &opts.git_exe,
                &opts.git_env,
                manifest.dir(),
                name,
            )?),
        };
        let git_dir = backend.as_ref().map(|b| b.git_dir.clone());
        let locs = Locations::resolve(&manifest, &home, git_dir.as_deref())?;
        if let DataLocation::Repo { url, path } = &manifest.manifest.data {
            backend = Some(GitBackend::data_repo(
                &opts.git_exe,
                &opts.git_env,
                &locs,
                url,
                path,
            )?);
        }
        locs.prepare_local()?;
        let index = open_index(&locs)?;
        let trusted = trust::is_trusted(&home, &locs)?;
        let actor = match (opts.actor.take(), &opts.actor_env) {
            (Some(a), _) => a,
            (None, Some(env)) => actor::cli_actor(env, &settings, opts.recorded_model.as_deref()),
            (None, None) => actor::human_actor(&settings),
        };
        let mut engine = Engine {
            home,
            settings,
            manifest,
            locs,
            index,
            clock: opts.clock,
            actor,
            trusted,
            replica: None,
            git: None,
            write_lock: None,
            lock_depth: 0,
            lock_wait: opts.lock_wait.take(),
            command: opts.command,
            long_lived: opts.long_lived,
            last_full_listing: None,
            epoch: String::new(),
            blocked: Vec::new(),
            warnings: Vec::new(),
            view_reports: Vec::new(),
            lease_rule: LeaseRule::LocalBounded,
            views_enabled: opts.views,
            views_seq: None,
            random: opts.random.unwrap_or_else(crate::ids::os_random),
            op_depth: 0,
            git_interactive: opts.git_interactive,
        };
        engine.replica = crate::write::read_replica_id(&engine.locs);
        if let Some(mut b) = backend {
            let lock = engine.lock_options();
            b.open_repo(
                &engine.locs,
                &engine.settings,
                engine.git_interactive,
                &lock,
            )?;
            engine.git = Some(b);
        }
        match engine.ensure_index() {
            Ok(()) => {}
            Err(e) if e.code == ErrorCode::InvalidData && opts.allow_blocked => {}
            Err(e) => return Err(e),
        }
        if engine.needs_materialize() {
            let r = engine.with_write_lock(|e| {
                e.materialize_locked()?;
                e.refresh_locked()?;
                let paths: Vec<String> = e.committed_paths()?.into_iter().collect();
                e.mark_committed(&paths)
            });
            match r {
                Ok(()) => {}
                Err(e) if e.code == ErrorCode::InvalidData && opts.allow_blocked => {}
                Err(e) => return Err(e),
            }
        }
        match engine.refresh() {
            Ok(_) => {}
            Err(e) if e.code == ErrorCode::InvalidData && opts.allow_blocked => {}
            Err(e) => return Err(e),
        }
        Ok(engine)
    }

    /// Creates a project (runtime.md section 12; cli.md section 6.1): the data location, the
    /// local state, `.matyan.toml`, `.matyan/.gitignore`, and the trust entry. Refuses with
    /// `E_EXISTS` when the manifest directory already has a manifest.
    pub fn init(init: InitOptions, mut opts: OpenOptions) -> Result<(Engine, InitReport)> {
        let cwd = fsutil::canonicalize(&opts.cwd)?;
        let git = crate::gitmode::try_git(&opts.git_exe, &opts.git_env);
        let toplevel = match &git {
            Some(g) => g.show_toplevel(&cwd).ok().flatten(),
            None => None,
        };
        let data_text = match &init.data {
            Some(d) => d.clone(),
            None if toplevel.is_some() => format!("branch:{DEFAULT_BRANCH}"),
            None => {
                return Err(Error::arg(
                    "not inside a git work tree, so --data is required: `dir:<path>` for a \
                     plain directory (for example `--data dir:.matyan-data`), or run `git \
                     init` first for branch mode",
                ));
            }
        };
        let data = DataLocation::parse(&data_text)?;
        let dir = match &init.dir {
            Some(d) => {
                let d = if d.is_absolute() {
                    d.clone()
                } else {
                    cwd.join(d)
                };
                std::fs::create_dir_all(&d)
                    .map_err(|e| crate::error::io_error("create the directory", &d, e))?;
                fsutil::canonicalize(&d)?
            }
            None => match (&data, &toplevel) {
                (DataLocation::Branch { .. }, Some(top)) => fsutil::canonicalize(top)?,
                (DataLocation::Branch { .. }, None) => {
                    return Err(Error::arg(format!(
                        "`{data_text}` keeps the data on a branch of this git repository, but \
                         {} is not inside a git work tree; run `git init`, or use \
                         `--data dir:<path>`",
                        cwd.display()
                    )));
                }
                _ => toplevel
                    .as_ref()
                    .map(|t| fsutil::canonicalize(t))
                    .transpose()?
                    .unwrap_or(cwd.clone()),
            },
        };
        let manifest_path = dir.join(MANIFEST_FILE_NAME);
        if manifest_path.exists() {
            return Err(Error::new(
                ErrorCode::Exists,
                format!("{} already exists", manifest_path.display()),
            )
            .with_hint("this directory is already connected; run `matyan status`"));
        }
        let project = match &init.project {
            Some(p) => p.clone(),
            None => default_project_id(&dir),
        };
        let prefix = match &init.prefix {
            Some(p) => p.clone(),
            None => default_prefix(&project),
        };
        let manifest = Manifest::new(&project, &prefix, data.clone())?;
        let mf = ManifestFile {
            path: manifest_path.clone(),
            manifest: manifest.clone(),
        };
        let home = opts.env.matyan_home()?;
        let settings = Settings::load(&home, &opts.env)?;

        let mut report = InitReport {
            project: project.clone(),
            prefix: prefix.clone(),
            manifest: manifest_path.to_string_lossy().into_owned(),
            data: data_text.clone(),
            adopted: false,
            changes: 0,
            remote: None,
            data_note: "new, empty".into(),
        };

        match &data {
            DataLocation::Dir { .. } => {
                let locs = Locations::resolve(&mf, &home, None)?;
                locs.prepare_local()?;
                locs.prepare_data_dir()?;
                let existing = matyan_store::changes::list_ops(&locs.project_dir)?
                    .files
                    .len();
                if existing > 0 {
                    report.adopted = true;
                    report.data_note = format!("adopted, {existing} changes");
                }
                manifest.write(&manifest_path)?;
                trust::trust(&home, &locs, TrustHow::Init)?;
            }
            DataLocation::Branch { .. } | DataLocation::Repo { .. } => {
                let (mut backend, locs) = match &data {
                    DataLocation::Branch { name } => {
                        let backend =
                            GitBackend::discover(&opts.git_exe, &opts.git_env, &dir, name)?;
                        let locs = Locations::resolve(&mf, &home, Some(&backend.git_dir))?;
                        (backend, locs)
                    }
                    DataLocation::Repo { url, path } => {
                        let locs = Locations::resolve(&mf, &home, None)?;
                        let backend =
                            GitBackend::data_repo(&opts.git_exe, &opts.git_env, &locs, url, path)?;
                        (backend, locs)
                    }
                    DataLocation::Dir { .. } => unreachable!("handled above"),
                };
                locs.prepare_local()?;
                let lock_options = LockOptions {
                    timeout: settings.lock_timeout,
                    project: Some(project.clone()),
                    command: opts.command.clone(),
                    actor: Some(actor::human_actor(&settings).id()),
                };
                backend.open_repo(&locs, &settings, opts.git_interactive, &lock_options)?;
                let lock = Lock::acquire_with_progress(
                    &locs.write_lock_path(),
                    &lock_options,
                    &mut |w| {
                        if let Some(cb) = opts.lock_wait.as_mut() {
                            cb(w)
                        }
                    },
                )?;
                let outcome = backend.init_branch(&locs, &project)?;
                drop(lock);
                report.adopted = outcome.adopted;
                report.changes = outcome.changes;
                report.remote = backend.remote.clone();
                report.data_note = outcome.note;
                manifest.write(&manifest_path)?;
                trust::trust(&home, &locs, TrustHow::Init)?;
            }
        }
        opts.manifest = Some(manifest_path);
        let engine = Engine::open(opts)?;
        if report.adopted && report.changes == 0 {
            report.changes = engine.index.change_count()?;
        }
        Ok((engine, report))
    }

    // ----- accessors ---------------------------------------------------------------------

    /// The project ID.
    pub fn project(&self) -> &str {
        &self.locs.project
    }

    /// The ticket ID prefix.
    pub fn prefix(&self) -> &str {
        &self.manifest.manifest.prefix
    }

    /// The manifest file (canonical path).
    pub fn manifest_path(&self) -> &Path {
        &self.locs.manifest_path
    }

    /// The manifest's `data` value, as written.
    pub fn data_string(&self) -> String {
        self.manifest.manifest.data.to_string()
    }

    /// Every path of the project on this machine.
    pub fn locations(&self) -> &Locations {
        &self.locs
    }

    /// The global directory (`MATYAN_HOME`).
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// The machine-level settings.
    pub fn machine_settings(&self) -> &Settings {
        &self.settings
    }

    /// Whether this machine trusts the project (runtime.md section 13).
    pub fn is_trusted(&self) -> bool {
        self.trusted
    }

    /// The actor writes are made as.
    pub fn actor(&self) -> &Actor {
        &self.actor
    }

    /// The actor ID of [`Engine::actor`].
    pub fn actor_id(&self) -> String {
        self.actor.id()
    }

    /// Changes the actor (the MCP server learns the client's name at `initialize`, and the
    /// model at `resume`).
    pub fn set_actor(&mut self, actor: Actor) {
        self.actor = actor;
    }

    /// This replica's ID, if one was created.
    pub fn replica_id(&self) -> Option<&ReplicaId> {
        self.replica.as_ref()
    }

    /// The index, for clients that query it directly (read-only use; every write goes through
    /// the engine). Call [`Engine::refresh`] first.
    pub fn index(&self) -> &Index {
        &self.index
    }

    /// The lease rule used for "claimed right now" ([`LeaseRule::LocalBounded`]).
    pub fn lease_rule(&self) -> LeaseRule {
        self.lease_rule
    }

    /// The clock.
    pub fn clock(&self) -> &SharedClock {
        &self.clock
    }

    /// Now, on the engine's clock.
    pub fn now_ms(&self) -> u64 {
        self.clock.now_ms()
    }

    /// The bad files that block the project, empty when it is open.
    pub fn blocked_files(&self) -> &[crate::error::BadFile] {
        &self.blocked
    }

    /// Takes the warnings collected since the last call.
    pub fn take_warnings(&mut self) -> Vec<Warning> {
        std::mem::take(&mut self.warnings)
    }

    /// Takes the view ingestion reports collected since the last call (rejected view edits,
    /// unparsable views), for the MCP `view_rejected` notice.
    pub fn take_view_reports(&mut self) -> Vec<crate::viewedit::ViewReport> {
        std::mem::take(&mut self.view_reports)
    }

    pub(crate) fn warn(&mut self, kind: &str, subject: Option<String>, message: impl Into<String>) {
        let w = Warning {
            kind: kind.into(),
            subject,
            message: message.into(),
        };
        if !self.warnings.contains(&w) {
            self.warnings.push(w);
        }
    }

    /// Trusts the project on this machine (`matyan trust`).
    pub fn trust(&mut self) -> Result<matyan_store::TrustEntry> {
        let entry = trust::trust(&self.home, &self.locs, TrustHow::Trust)?;
        self.trusted = true;
        Ok(entry)
    }

    /// Revokes trust (`matyan trust --revoke`); `true` if it was trusted.
    pub fn revoke_trust(&mut self) -> Result<bool> {
        let removed = trust::untrust(&self.home, &self.locs)?;
        self.trusted = false;
        Ok(removed)
    }

    pub(crate) fn require_trusted(&self) -> Result<()> {
        if self.trusted {
            Ok(())
        } else {
            Err(Error::new(
                ErrorCode::Untrusted,
                format!(
                    "project {} is not trusted on this machine; writes and the project context \
                     are disabled",
                    self.locs.project
                ),
            )
            .with_hint(format!(
                "ask the human to run `matyan trust` in {}",
                self.locs.manifest_dir.display()
            )))
        }
    }

    // ----- locks -------------------------------------------------------------------------

    /// The options of this engine's locks: the write-lock timeout, the project, the command and
    /// the actor for the owner record.
    pub(crate) fn lock_options(&self) -> LockOptions {
        LockOptions {
            timeout: self.settings.lock_timeout,
            project: Some(self.locs.project.clone()),
            command: self.command.clone(),
            actor: Some(self.actor.id()),
        }
    }

    /// Runs `f` holding `write.lock`, taking it if this engine doesn't hold it yet (the engine
    /// never takes a lock it already holds; runtime.md section 1).
    pub(crate) fn with_write_lock<T>(
        &mut self,
        f: impl FnOnce(&mut Engine) -> Result<T>,
    ) -> Result<T> {
        if self.write_lock.is_none() {
            let options = LockOptions {
                timeout: self.settings.lock_timeout,
                project: Some(self.locs.project.clone()),
                command: self.command.clone(),
                actor: Some(self.actor.id()),
            };
            let path = self.locs.write_lock_path();
            let lock = match self.lock_wait.as_mut() {
                Some(cb) => Lock::acquire_with_progress(&path, &options, &mut |w| cb(w))?,
                None => Lock::acquire(&path, &options)?,
            };
            self.write_lock = Some(lock);
        }
        self.lock_depth += 1;
        // A panic inside `f` must not leave the lock held or counted: long-lived processes (the
        // MCP server, the TUI) catch it and go on, and the human's next write would wait for a
        // lock nobody uses.
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self)));
        self.lock_depth -= 1;
        if self.lock_depth == 0 {
            self.write_lock = None;
        }
        match out {
            Ok(out) => out,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    /// Tries `write.lock` once without waiting; runs `f` and returns `Some` if it got it.
    pub(crate) fn try_write_lock<T>(
        &mut self,
        f: impl FnOnce(&mut Engine) -> Result<T>,
    ) -> Result<Option<T>> {
        if self.write_lock.is_some() {
            return self.with_write_lock(f).map(Some);
        }
        let options = LockOptions {
            timeout: std::time::Duration::ZERO,
            project: Some(self.locs.project.clone()),
            command: self.command.clone(),
            actor: Some(self.actor.id()),
        };
        match Lock::try_acquire(&self.locs.write_lock_path(), &options)? {
            None => Ok(None),
            Some(lock) => {
                self.write_lock = Some(lock);
                self.with_write_lock(f).map(Some)
            }
        }
    }

    // ----- the index ---------------------------------------------------------------------

    /// Makes sure the index is built, current and bound to this project (runtime.md sections
    /// 3 step 5 and 7).
    pub(crate) fn ensure_index(&mut self) -> Result<()> {
        let status = match self.index.status() {
            Ok(s) => s,
            Err(IndexError::Corrupt(_)) => {
                self.with_write_lock(|e| {
                    let path = e.locs.index_path();
                    e.index = Index::open_in_memory(fold::FOLD_VERSION)?;
                    Index::remove_files(&path)
                        .map_err(|err| crate::error::io_error("remove", &path, err))?;
                    e.index = open_index(&e.locs)?;
                    Ok(())
                })?;
                self.index.status()?
            }
            Err(e @ IndexError::NewerIndex { .. }) => {
                return Err(Error::internal(e.to_string()));
            }
            Err(e) => return Err(e.into()),
        };
        if status != IndexStatus::Ready {
            self.with_write_lock(|e| e.rebuild_locked(false))?;
        }
        let key = self.locs.location_key();
        match self.index.binding()? {
            None => {
                self.with_write_lock(|e| {
                    if e.index.binding()?.is_none() {
                        e.index.bind(&e.locs.project, &key)?;
                    }
                    Ok(())
                })?;
            }
            Some((project, location)) => {
                if project == self.locs.project && location != key && state_dir_moved(&self.locs) {
                    // The whole state dir was copied or moved with the repo (runtime.md
                    // section 17): the index is still this project's; bind it to the new place.
                    self.with_write_lock(|e| Ok(e.index.bind(&e.locs.project, &key)?))?;
                    self.warn(
                        "rebound",
                        None,
                        format!("the state dir was copied or moved from {location}; the index now belongs to {key}"),
                    );
                } else {
                    self.index.check_binding(&self.locs.project, &key)?;
                }
            }
        }
        self.epoch = self.index.version()?.epoch;
        Ok(())
    }

    /// Rebuilds the index from every change file, under the write lock (runtime.md section 7).
    ///
    /// With invalid files and a working index, the rebuild is rolled back (runtime.md section
    /// 7): the index keeps its copies of the bytes, from which `doctor --fix` rewrites pending
    /// files, and the project is blocked. An index that can't be used anyway (missing, older
    /// schema, corrupt) is rebuilt from the valid files, and the project is blocked.
    pub(crate) fn rebuild_locked(&mut self, rebind: bool) -> Result<()> {
        if !self.locs.ops_dir().exists() {
            // A missing data dir: restore it from git and from the index's copies first, or
            // the rebuild would drop every pending change (runtime.md section 17).
            if self.restore_data_dir().is_err() {
                self.locs.prepare_data_dir()?;
            }
        }
        let scan = matyan_store::validate_all(&self.locs.project_dir)?;
        if !scan.invalid.is_empty() && matches!(self.index.status(), Ok(IndexStatus::Ready)) {
            let rejected: Vec<matyan_index::Rejected> = scan
                .invalid
                .iter()
                .map(|f| crate::refresh::rejected_row(&crate::error::bad_file(f)))
                .collect();
            self.index.replace_rejected(&rejected)?;
            self.blocked = scan.invalid.iter().map(crate::error::bad_file).collect();
            return Err(Error::invalid_data(self.blocked.clone()));
        }
        let now = self.clock.now_ms();
        let items = crate::refresh::ingest_items(&self.locs, &scan.changes);
        let committed = self.committed_paths()?;
        let items: Vec<_> = items
            .into_iter()
            .map(|i| {
                let c = committed.contains(&i.path);
                i.with_committed(c)
            })
            .collect();
        let key = self.locs.location_key();
        self.index
            .rebuild(&items, now, fold::fold_ticket, fold::fold_project)?;
        if rebind || self.index.binding()?.is_none() {
            self.index.bind(&self.locs.project, &key)?;
        }
        let rejected: Vec<matyan_index::Rejected> = scan
            .invalid
            .iter()
            .map(|f| crate::refresh::rejected_row(&crate::error::bad_file(f)))
            .collect();
        self.index.replace_rejected(&rejected)?;
        self.epoch = self.index.version()?.epoch;
        self.views_seq = None;
        self.blocked = scan.invalid.iter().map(crate::error::bad_file).collect();
        if !self.blocked.is_empty() {
            return Err(Error::invalid_data(self.blocked.clone()));
        }
        Ok(())
    }

    /// Paths of committed change files (branch mode), for the `committed` flag.
    pub(crate) fn committed_paths(&self) -> Result<std::collections::HashSet<String>> {
        match &self.git {
            Some(g) => g.committed_paths(&self.locs),
            None => Ok(Default::default()),
        }
    }
}

/// Whether `replica.json` names another state dir than this one: the state dir was copied or
/// moved (runtime.md section 4, step 2).
fn state_dir_moved(locs: &Locations) -> bool {
    let Ok(bytes) = std::fs::read(locs.replica_path()) else {
        return false;
    };
    let Ok(r) = serde_json::from_slice::<matyan_store::Replica>(&bytes) else {
        return false;
    };
    match fsutil::canonicalize(&locs.state_dir) {
        Ok(here) => here.to_string_lossy() != r.path,
        Err(_) => false,
    }
}

/// Opens `<state dir>/index.sqlite`, removing a corrupt file.
pub(crate) fn open_index(locs: &Locations) -> Result<Index> {
    match Index::open_in_state_dir(&locs.state_dir, fold::FOLD_VERSION) {
        Ok(i) => Ok(i),
        Err(IndexError::Corrupt(_)) => {
            let path = locs.index_path();
            Index::remove_files(&path).map_err(|e| crate::error::io_error("remove", &path, e))?;
            Ok(Index::open_in_state_dir(
                &locs.state_dir,
                fold::FOLD_VERSION,
            )?)
        }
        Err(e) => Err(e.into()),
    }
}

/// The default project ID (cli.md 6.1): the directory's name, lowercased, every character
/// outside `[a-z0-9-]` replaced by `-`, cut to 40; it must start with a letter or digit.
pub fn default_project_id(dir: &Path) -> String {
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut id: String = name
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .take(40)
        .collect();
    while id.starts_with('-') {
        id.remove(0);
    }
    if id.is_empty() {
        id = "project".into();
    }
    id
}

/// The default prefix (cli.md 6.1): the first two characters of the project ID that are letters
/// or digits, starting with a letter.
pub fn default_prefix(project: &str) -> String {
    let chars: Vec<char> = project
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        .collect();
    let start = chars.iter().position(|c| c.is_ascii_lowercase());
    match start {
        Some(i) => chars[i..].iter().take(2).collect(),
        None => "mt".into(),
    }
}

/// A shared handle for the random source, for tests.
pub fn random_from(f: impl Fn(&mut [u8]) + Send + Sync + 'static) -> RandomSource {
    Arc::new(f)
}
