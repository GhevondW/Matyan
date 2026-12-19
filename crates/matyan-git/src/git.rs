//! The git executable and how every command is run (runtime.md section 9.2).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::error::GitError;
use crate::exec::{self, Invocation, Output};
use crate::version::GitVersion;

/// The variables git treats as repository-local (`git rev-parse --local-env-vars` of git
/// 2.50). They are unset for every command, together with whatever the installed git
/// prints, so a `GIT_DIR` or `GIT_INDEX_FILE` inherited from a hook or an alias can never
/// redirect Matyan's commands.
const KNOWN_LOCAL_ENV_VARS: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

/// The `-c` settings passed to every command (runtime.md section 9.2), except
/// `core.hooksPath`, which needs the hooks dir of a [`crate::Repo`].
pub(crate) fn safe_config() -> Vec<&'static str> {
    let mut c = vec![
        "core.autocrlf=false",
        "core.eol=lf",
        "core.safecrlf=false",
        "commit.gpgSign=false",
        "color.ui=false",
    ];
    if cfg!(windows) {
        c.push("core.longpaths=true");
    }
    c
}

/// The default timeout of local commands (runtime.md section 9.2).
pub const DEFAULT_LOCAL_TIMEOUT: Duration = Duration::from_secs(60);
/// The default timeout of network commands (`[sync] timeout_s`).
pub const DEFAULT_NETWORK_TIMEOUT: Duration = Duration::from_secs(120);

/// A checked git executable. Cheap to clone; create one per process.
///
/// [`Git::new`] runs `git --version` once and refuses git older than 2.31, then asks git
/// for its repository-local environment variables. Every command later run through this
/// handle (directly, or through a [`crate::Repo`]):
///
/// - has those variables unset (`GIT_DIR`, `GIT_INDEX_FILE`, `GIT_WORK_TREE`, ...); only
///   the scratch-index procedures set `GIT_INDEX_FILE` again;
/// - runs with `LC_ALL=C`, so stderr can be classified, and with stdin from the null device
///   unless the command is fed input;
/// - gets the safe `-c` config of runtime.md section 9.2;
/// - gets the extra environment given to [`GitBuilder::env`], applied last (tests use it to
///   isolate git from the user's configuration).
#[derive(Clone, Debug)]
pub struct Git {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    exe: PathBuf,
    version: GitVersion,
    env_remove: Vec<String>,
    env: Vec<(OsString, OsString)>,
}

/// Builds a [`Git`] with extra environment variables.
#[derive(Clone, Debug)]
pub struct GitBuilder {
    exe: PathBuf,
    env: Vec<(OsString, OsString)>,
}

impl GitBuilder {
    /// Sets an environment variable for every git command run through the resulting
    /// handle. Applied after the repository-local variables are unset.
    pub fn env(mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> GitBuilder {
        self.env
            .push((key.as_ref().to_os_string(), value.as_ref().to_os_string()));
        self
    }

    /// Checks the version and returns the handle.
    pub fn build(self) -> Result<Git, GitError> {
        let mut inner = Inner {
            exe: self.exe,
            version: GitVersion::MINIMUM,
            env_remove: KNOWN_LOCAL_ENV_VARS.iter().map(|s| s.to_string()).collect(),
            env: self.env,
        };
        let out = run_plain(&inner, &["--version"], None)?;
        let text = out.stdout_text();
        if !out.success() {
            return Err(GitError::Failed {
                command: "--version".into(),
                code: out.code,
                stderr: out.stderr_text(),
            });
        }
        let version = GitVersion::parse(&text).ok_or(GitError::UnknownVersion { output: text })?;
        if !version.is_supported() {
            return Err(GitError::TooOld { found: version });
        }
        inner.version = version;
        // Outside any repository: run in the temp dir.
        let tmp = std::env::temp_dir();
        if let Ok(out) = run_plain(&inner, &["rev-parse", "--local-env-vars"], Some(&tmp))
            && out.success()
        {
            for var in out.stdout_text().lines().map(str::trim) {
                if !var.is_empty() && !inner.env_remove.iter().any(|v| v == var) {
                    inner.env_remove.push(var.to_string());
                }
            }
        }
        Ok(Git {
            inner: Arc::new(inner),
        })
    }
}

/// Runs git with the base environment only (no `-c`, no repo), for the version probe.
fn run_plain(inner: &Inner, args: &[&str], cwd: Option<&Path>) -> Result<Output, GitError> {
    exec::run(Invocation {
        exe: inner.exe.clone(),
        args: args.iter().map(OsString::from).collect(),
        env_remove: inner.env_remove.clone(),
        env: base_env(&inner.env),
        cwd: cwd.map(Path::to_path_buf),
        stdin: None,
        timeout: DEFAULT_LOCAL_TIMEOUT,
        own_process_group: false,
        name: args.first().copied().unwrap_or("git").to_string(),
    })
}

fn base_env(extra: &[(OsString, OsString)]) -> Vec<(OsString, OsString)> {
    let mut env = vec![(OsString::from("LC_ALL"), OsString::from("C"))];
    env.extend(extra.iter().cloned());
    env
}

impl Git {
    /// Checks `exe` (the engine passes `MATYAN_GIT`, else `git`, found on `PATH`) and
    /// returns a handle. Fails with [`GitError::TooOld`] for git below 2.31, whose message
    /// is `git 2.31 or later is required (found git X.Y.Z)`.
    pub fn new(exe: impl Into<PathBuf>) -> Result<Git, GitError> {
        Git::builder(exe).build()
    }

    /// Starts a builder, to add environment variables before the version check.
    pub fn builder(exe: impl Into<PathBuf>) -> GitBuilder {
        GitBuilder {
            exe: exe.into(),
            env: Vec::new(),
        }
    }

    /// The version found by [`Git::new`].
    pub fn version(&self) -> GitVersion {
        self.inner.version
    }

    /// The executable.
    pub fn exe(&self) -> &Path {
        &self.inner.exe
    }

    /// The value an environment variable will have in git's environment: the builder's
    /// value if one was set, else this process's (unless it is a repository-local
    /// variable, which is always unset).
    pub fn env_value(&self, key: &str) -> Option<OsString> {
        if let Some((_, v)) = self.inner.env.iter().rev().find(|(k, _)| k == key) {
            return Some(v.clone());
        }
        if self.inner.env_remove.iter().any(|v| v == key) {
            return None;
        }
        std::env::var_os(key)
    }

    /// Builds an invocation with the safe config, the environment rules and the given
    /// prefix arguments (`--git-dir=...`, `-C ...`, extra `-c`).
    pub(crate) fn invocation(&self, spec: InvocationSpec) -> Invocation {
        let mut args: Vec<OsString> = spec.prefix;
        for c in safe_config() {
            args.push("-c".into());
            args.push(c.into());
        }
        args.extend(spec.extra_config);
        args.extend(spec.args);
        let mut env = base_env(&self.inner.env);
        env.extend(spec.env);
        Invocation {
            exe: self.inner.exe.clone(),
            args,
            env_remove: self.inner.env_remove.clone(),
            env,
            cwd: spec.cwd,
            stdin: spec.stdin,
            timeout: spec.timeout,
            own_process_group: spec.own_process_group,
            name: spec.name,
        }
    }

    /// `git rev-parse --path-format=absolute --git-common-dir`, run in `dir`: the `<G>` of
    /// runtime.md section 2. It is the same from the main worktree, from any linked
    /// worktree and from inside `<G>`. Fails with [`GitError::NotARepository`] outside a
    /// repository.
    pub fn common_dir(&self, dir: &Path) -> Result<PathBuf, GitError> {
        self.rev_parse_path(dir, &["--path-format=absolute", "--git-common-dir"])?
            .ok_or_else(|| GitError::parse("rev-parse", "--git-common-dir printed nothing"))
    }

    /// `git rev-parse --show-toplevel`, run in `dir`: the root of the worktree that
    /// contains `dir` (`matyan init` puts the manifest there). `None` in a bare repository
    /// or inside the git dir.
    pub fn show_toplevel(&self, dir: &Path) -> Result<Option<PathBuf>, GitError> {
        let out = self.discovery(dir, &["rev-parse", "--is-inside-work-tree"])?;
        if out.stdout_text().trim() != "true" {
            return Ok(None);
        }
        self.rev_parse_path(dir, &["--show-toplevel"])
    }

    fn rev_parse_path(&self, dir: &Path, flags: &[&str]) -> Result<Option<PathBuf>, GitError> {
        let mut args = vec!["rev-parse"];
        args.extend_from_slice(flags);
        let out = self.discovery(dir, &args)?;
        let text = out.stdout_text();
        let line = text.trim_end_matches(['\n', '\r']);
        if line.is_empty() {
            return Ok(None);
        }
        Ok(Some(PathBuf::from(line)))
    }

    /// Runs a read-only discovery command with `-C <dir>` (there is no git dir yet).
    fn discovery(&self, dir: &Path, args: &[&str]) -> Result<Output, GitError> {
        let prefix = vec![OsString::from("-C"), dir.as_os_str().to_os_string()];
        let inv = self.invocation(InvocationSpec {
            prefix,
            args: args.iter().map(OsString::from).collect(),
            name: args.first().copied().unwrap_or("git").to_string(),
            timeout: DEFAULT_LOCAL_TIMEOUT,
            ..InvocationSpec::default()
        });
        let out = exec::run(inv)?;
        if out.success() {
            return Ok(out);
        }
        let stderr = out.stderr_text();
        if stderr.contains("not a git repository") || stderr.contains("cannot change to") {
            return Err(GitError::NotARepository {
                dir: dir.to_path_buf(),
                stderr,
            });
        }
        Err(GitError::Failed {
            command: args.first().copied().unwrap_or("git").to_string(),
            code: out.code,
            stderr,
        })
    }
}

/// The parts of one invocation that differ between commands.
#[derive(Default)]
pub(crate) struct InvocationSpec {
    pub prefix: Vec<OsString>,
    pub extra_config: Vec<OsString>,
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, OsString)>,
    pub cwd: Option<PathBuf>,
    pub stdin: Option<Vec<u8>>,
    pub timeout: Duration,
    pub own_process_group: bool,
    pub name: String,
}
