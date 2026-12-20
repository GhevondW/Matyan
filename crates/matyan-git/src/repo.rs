//! A repository handle: `git --git-dir=<git dir> <safe config> <subcommand>`, never relying
//! on the current directory (runtime.md section 9.2).

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use crate::error::GitError;
use crate::exec::{self, Output};
use crate::git::{DEFAULT_LOCAL_TIMEOUT, DEFAULT_NETWORK_TIMEOUT, Git, InvocationSpec};
use crate::oid::{self, ObjectFormat, ObjectId};

/// How a [`Repo`] runs git.
#[derive(Clone, Debug)]
pub struct RepoOptions {
    /// The empty directory that `core.hooksPath` points at (`<lock dir>/no-hooks`). It is
    /// created if missing; [`Repo::open`] refuses a non-empty one.
    pub hooks_dir: PathBuf,
    /// `false` (the default) is runtime.md's non-interactive mode: `GIT_TERMINAL_PROMPT=0`,
    /// `GCM_INTERACTIVE=never`, ssh `BatchMode=yes` unless the user configured ssh, and on
    /// Unix each command in its own process group so a timeout kills the whole tree.
    /// `true` lets git and ssh prompt on the terminal; the child then stays in the
    /// terminal's process group, and a timeout kills only git itself.
    pub interactive: bool,
    /// Timeout of local commands. Default 60 s.
    pub local_timeout: Duration,
    /// Timeout of network commands (fetch, push, ls-remote, clone). Default 120 s.
    pub network_timeout: Duration,
    /// The machine name, for the fallback identity `matyan <matyan@<machine>.invalid>`
    /// used when git has no `user.name` or `user.email`.
    pub machine: String,
    /// The working directory of every command: where a relative local remote URL (`git
    /// remote add origin ../remote.git`) resolves, as it does for the user's own git (the
    /// code repo's top level in branch mode). `None` runs in the git dir.
    pub work_dir: Option<PathBuf>,
}

impl RepoOptions {
    /// Non-interactive options with the default timeouts and machine `localhost`.
    pub fn new(hooks_dir: impl Into<PathBuf>) -> RepoOptions {
        RepoOptions {
            hooks_dir: hooks_dir.into(),
            interactive: false,
            local_timeout: DEFAULT_LOCAL_TIMEOUT,
            network_timeout: DEFAULT_NETWORK_TIMEOUT,
            machine: "localhost".to_string(),
            work_dir: None,
        }
    }

    /// Sets [`RepoOptions::work_dir`].
    pub fn work_dir(mut self, dir: Option<PathBuf>) -> RepoOptions {
        self.work_dir = dir;
        self
    }

    /// Sets [`RepoOptions::interactive`].
    pub fn interactive(mut self, yes: bool) -> RepoOptions {
        self.interactive = yes;
        self
    }

    /// Sets [`RepoOptions::local_timeout`].
    pub fn local_timeout(mut self, t: Duration) -> RepoOptions {
        self.local_timeout = t;
        self
    }

    /// Sets [`RepoOptions::network_timeout`].
    pub fn network_timeout(mut self, t: Duration) -> RepoOptions {
        self.network_timeout = t;
        self
    }

    /// Sets [`RepoOptions::machine`].
    pub fn machine(mut self, m: impl Into<String>) -> RepoOptions {
        self.machine = m.into();
        self
    }
}

/// A git repository addressed by its git dir: `<G>` in branch mode (the code repo's common
/// dir), the bare clone in repo mode.
///
/// No method touches `HEAD`, the user's index or any worktree. Methods that change refs or
/// the scratch index expect the caller to hold `write.lock` (runtime.md section 8); that is
/// noted on each.
#[derive(Debug)]
pub struct Repo {
    git: Git,
    git_dir: PathBuf,
    opts: RepoOptions,
    format: ObjectFormat,
    empty_tree: OnceLock<ObjectId>,
    identity: OnceLock<Vec<OsString>>,
    ssh_configured: OnceLock<bool>,
}

impl Repo {
    /// Opens the repository at `git_dir`. Creates the hooks dir if needed (and refuses one
    /// that holds anything), and reads the object format, which also checks that `git_dir`
    /// is a repository.
    pub fn open(git: &Git, git_dir: impl AsRef<Path>, opts: RepoOptions) -> Result<Repo, GitError> {
        let git_dir = exec::absolute(git_dir.as_ref())?;
        let opts = RepoOptions {
            hooks_dir: exec::absolute(&opts.hooks_dir)?,
            ..opts
        };
        prepare_hooks_dir(&opts.hooks_dir)?;
        let mut repo = Repo {
            git: git.clone(),
            git_dir,
            opts,
            format: ObjectFormat::Sha1,
            empty_tree: OnceLock::new(),
            identity: OnceLock::new(),
            ssh_configured: OnceLock::new(),
        };
        let out = repo
            .command(["rev-parse", "--show-object-format"])
            .output()?;
        if !out.success() {
            return Err(GitError::NotARepository {
                dir: repo.git_dir.clone(),
                stderr: out.stderr_text(),
            });
        }
        let name = out.stdout_text();
        repo.format = ObjectFormat::from_name(name.trim()).ok_or_else(|| {
            GitError::parse("rev-parse", format!("unknown object format {name:?}"))
        })?;
        Ok(repo)
    }

    /// The git dir (absolute).
    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    /// The options this handle was opened with.
    pub fn options(&self) -> &RepoOptions {
        &self.opts
    }

    /// The [`Git`] handle.
    pub fn git(&self) -> &Git {
        &self.git
    }

    /// The repository's object format (`rev-parse --show-object-format`).
    pub fn object_format(&self) -> ObjectFormat {
        self.format
    }

    /// The empty tree of this repository, from `git mktree </dev/null` (never a hard-coded
    /// ID). Cached.
    pub fn empty_tree(&self) -> Result<ObjectId, GitError> {
        if let Some(t) = self.empty_tree.get() {
            return Ok(t.clone());
        }
        let out = self.command(["mktree"]).stdin(Vec::new()).run()?;
        let id = oid::parse_single("mktree", &out.stdout)?;
        Ok(self.empty_tree.get_or_init(|| id).clone())
    }

    /// Starts a git command in this repository. The engine may use it for anything this
    /// crate does not wrap; every rule of runtime.md section 9.2 still applies.
    pub fn command<I, S>(&self, args: I) -> GitCommand<'_>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args: Vec<OsString> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
        GitCommand {
            repo: self,
            args,
            stdin: None,
            index_file: None,
            network: false,
            read_only: false,
            identity: false,
            timeout: None,
        }
    }

    /// `git config --get <key>`; `None` if unset.
    pub fn config_get(&self, key: &str) -> Result<Option<String>, GitError> {
        let out = self.command(["config", "--get", key]).output()?;
        match out.code {
            Some(0) => Ok(Some(
                out.stdout_text().trim_end_matches(['\n', '\r']).to_string(),
            )),
            Some(1) => Ok(None),
            _ => Err(failed("config", &out)),
        }
    }

    /// Resolves a full ref name (`refs/heads/<b>`, `refs/remotes/<r>/<b>`) to the object it
    /// points at, the `git rev-parse -q --verify <ref>` of runtime.md section 9.4. `None` if
    /// the ref does not exist.
    ///
    /// The lookup is exact, as `update-ref` is: `rev-parse` would fall back to other refs
    /// when the ref is missing (`refs/tags/refs/heads/<b>`, a tag any remote can create, or
    /// `refs/heads/refs/heads/<b>`), so it reads [`Repo::read_refs`] instead.
    pub fn resolve_ref(&self, refname: &str) -> Result<Option<ObjectId>, GitError> {
        check_refname(refname)?;
        Ok(self.read_refs(&[refname])?.remove(refname))
    }

    /// Whether a full ref name exists.
    pub fn ref_exists(&self, refname: &str) -> Result<bool, GitError> {
        Ok(self.resolve_ref(refname)?.is_some())
    }

    /// Reads several refs at once with `git for-each-ref --format='%(refname) %(objectname)'`,
    /// which does not fail when some are missing (runtime.md section 11). Returns only the
    /// refs that exist, keyed by their full name.
    pub fn read_refs(&self, refnames: &[&str]) -> Result<HashMap<String, ObjectId>, GitError> {
        for r in refnames {
            check_refname(r)?;
        }
        let mut args: Vec<&str> = vec!["for-each-ref", "--format=%(refname) %(objectname)", "--"];
        args.extend_from_slice(refnames);
        let out = self.command(&args).read_only().run()?;
        let mut map = HashMap::new();
        for line in out.stdout_text().lines() {
            let Some((name, id)) = line.rsplit_once(' ') else {
                continue;
            };
            if refnames.contains(&name) {
                map.insert(name.to_string(), ObjectId::parse(id)?);
            }
        }
        Ok(map)
    }

    /// Compare-and-set ref update: `git update-ref -m <reflog> <ref> <new> <expected>`, where
    /// `expected = None` means "the ref must not exist yet" (git's empty old value). If the
    /// ref moved, git refuses and this returns [`RefUpdate::Moved`] with the current value,
    /// so the caller can start over (runtime.md section 9.4, P-commit step 10).
    ///
    /// Caller holds `write.lock` when the ref is `refs/heads/<b>`.
    pub fn update_ref(
        &self,
        refname: &str,
        new: &ObjectId,
        expected: Option<&ObjectId>,
        reflog_message: &str,
    ) -> Result<RefUpdate, GitError> {
        check_refname(refname)?;
        let old = expected.map(|e| e.as_str().to_string()).unwrap_or_default();
        let out = self
            .command([
                "update-ref",
                "-m",
                reflog_message,
                refname,
                new.as_str(),
                old.as_str(),
            ])
            .identity()
            .output()?;
        if out.success() {
            return Ok(RefUpdate::Updated);
        }
        let current = self.resolve_ref(refname)?;
        if current.as_ref() != expected {
            return Ok(RefUpdate::Moved { current });
        }
        Err(failed("update-ref", &out))
    }

    /// Unconditional ref update (`git update-ref <ref> <new>`), for the remote-tracking ref
    /// after a successful push.
    pub fn set_ref(
        &self,
        refname: &str,
        new: &ObjectId,
        reflog_message: &str,
    ) -> Result<(), GitError> {
        check_refname(refname)?;
        self.command(["update-ref", "-m", reflog_message, refname, new.as_str()])
            .identity()
            .run()?;
        Ok(())
    }

    /// Deletes ref lock files (`<git dir>/<ref>.lock`) older than `older_than` that a killed
    /// git left behind (runtime.md section 16: 60 s, under `sync.lock` and `write.lock`).
    /// Returns the files removed. Only the files backend has such lock files.
    pub fn remove_stale_ref_locks(
        &self,
        refnames: &[&str],
        older_than: Duration,
    ) -> Result<Vec<PathBuf>, GitError> {
        let mut removed = Vec::new();
        for r in refnames {
            check_refname(r)?;
            let mut lock = self.git_dir.clone();
            for seg in r.split('/') {
                lock.push(seg);
            }
            let mut name = lock.file_name().unwrap_or_default().to_os_string();
            name.push(".lock");
            lock.set_file_name(name);
            let Ok(meta) = std::fs::metadata(&lock) else {
                continue;
            };
            let age = meta
                .modified()
                .ok()
                .and_then(|m| SystemTime::now().duration_since(m).ok())
                .unwrap_or_default();
            if age >= older_than {
                std::fs::remove_file(&lock)
                    .map_err(|e| GitError::io(format!("removing {}", lock.display()), e))?;
                removed.push(lock);
            }
        }
        Ok(removed)
    }

    /// `git merge-base --is-ancestor <ancestor> <descendant>`.
    pub fn is_ancestor(
        &self,
        ancestor: &ObjectId,
        descendant: &ObjectId,
    ) -> Result<bool, GitError> {
        let out = self
            .command([
                "merge-base",
                "--is-ancestor",
                ancestor.as_str(),
                descendant.as_str(),
            ])
            .output()?;
        match out.code {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(failed("merge-base", &out)),
        }
    }

    /// Every merge base: `git merge-base --all <a> <b>`. Empty for unrelated histories.
    pub fn merge_bases(&self, a: &ObjectId, b: &ObjectId) -> Result<Vec<ObjectId>, GitError> {
        let out = self
            .command(["merge-base", "--all", a.as_str(), b.as_str()])
            .output()?;
        match out.code {
            Some(0) => out
                .stdout_text()
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| ObjectId::parse(l.trim()))
                .collect(),
            Some(1) => Ok(Vec::new()),
            _ => Err(failed("merge-base", &out)),
        }
    }

    /// `git symbolic-ref -q HEAD`, as a branch name: in a repo-mode bare clone this is the
    /// remote's default branch (or `init.defaultBranch` for an empty remote). `None` if
    /// `HEAD` is detached or not under `refs/heads/`.
    pub fn head_branch(&self) -> Result<Option<String>, GitError> {
        let out = self.command(["symbolic-ref", "-q", "HEAD"]).output()?;
        match out.code {
            Some(0) => Ok(out
                .stdout_text()
                .trim()
                .strip_prefix("refs/heads/")
                .map(str::to_string)),
            Some(1) => Ok(None),
            _ => Err(failed("symbolic-ref", &out)),
        }
    }

    /// `git rev-parse --is-bare-repository`.
    pub fn is_bare(&self) -> Result<bool, GitError> {
        let out = self.command(["rev-parse", "--is-bare-repository"]).run()?;
        Ok(out.stdout_text().trim() == "true")
    }

    /// The `-c user.name=... -c user.email=...` fallback (runtime.md section 9.2): added for
    /// each of the two that git config does not set. `GIT_AUTHOR_*` and `GIT_COMMITTER_*`
    /// still win when set, because git prefers them over config.
    fn identity_args(&self) -> Result<Vec<OsString>, GitError> {
        if let Some(v) = self.identity.get() {
            return Ok(v.clone());
        }
        let mut args = Vec::new();
        if self.config_get("user.name")?.is_none_or(|s| s.is_empty()) {
            args.push("-c".into());
            args.push("user.name=matyan".into());
        }
        if self.config_get("user.email")?.is_none_or(|s| s.is_empty()) {
            args.push("-c".into());
            args.push(format!("user.email=matyan@{}.invalid", self.opts.machine).into());
        }
        Ok(self.identity.get_or_init(|| args).clone())
    }

    /// Whether the user set up ssh themselves (`GIT_SSH_COMMAND`, `GIT_SSH` or
    /// `core.sshCommand`), in which case non-interactive mode leaves ssh alone.
    fn ssh_configured(&self) -> Result<bool, GitError> {
        if let Some(v) = self.ssh_configured.get() {
            return Ok(*v);
        }
        let yes = self.git.env_value("GIT_SSH_COMMAND").is_some()
            || self.git.env_value("GIT_SSH").is_some()
            || self.config_get("core.sshCommand")?.is_some();
        Ok(*self.ssh_configured.get_or_init(|| yes))
    }

    pub(crate) fn non_interactive_env(
        &self,
        network: bool,
    ) -> Result<Vec<(OsString, OsString)>, GitError> {
        let mut env = Vec::new();
        if self.opts.interactive {
            return Ok(env);
        }
        env.push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
        env.push(("GCM_INTERACTIVE".into(), "never".into()));
        if network && !self.ssh_configured()? {
            env.push(("GIT_SSH_COMMAND".into(), "ssh -o BatchMode=yes".into()));
        }
        Ok(env)
    }
}

/// Creates the hooks dir if needed and refuses one that holds anything, so that no hook
/// runs (runtime.md section 9.2).
pub(crate) fn prepare_hooks_dir(dir: &Path) -> Result<(), GitError> {
    std::fs::create_dir_all(dir)
        .map_err(|e| GitError::io(format!("creating {}", dir.display()), e))?;
    let mut entries = std::fs::read_dir(dir)
        .map_err(|e| GitError::io(format!("reading {}", dir.display()), e))?;
    if entries.next().is_some() {
        return Err(GitError::InvalidInput(format!(
            "the hooks directory {} must be empty, so that no hook runs",
            dir.display()
        )));
    }
    Ok(())
}

/// The result of a compare-and-set ref update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefUpdate {
    /// The ref now points at the new value.
    Updated,
    /// The ref was not at the expected value; nothing changed.
    Moved {
        /// Where the ref is now (`None`: it does not exist).
        current: Option<ObjectId>,
    },
}

/// One git command in a [`Repo`], built step by step and then run.
#[must_use = "a GitCommand does nothing until it is run"]
pub struct GitCommand<'r> {
    repo: &'r Repo,
    args: Vec<OsString>,
    stdin: Option<Vec<u8>>,
    index_file: Option<PathBuf>,
    network: bool,
    read_only: bool,
    identity: bool,
    timeout: Option<Duration>,
}

impl GitCommand<'_> {
    /// Feeds these bytes to git's stdin (otherwise stdin is the null device).
    pub fn stdin(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.stdin = Some(bytes.into());
        self
    }

    /// Runs with `GIT_INDEX_FILE=<path>` (the scratch index), plus `core.splitIndex=false`
    /// and `core.fsmonitor=false` so no file is written next to the user's index.
    pub fn index_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.index_file = Some(path.into());
        self
    }

    /// Marks a network command: the network timeout, and ssh `BatchMode` in
    /// non-interactive mode.
    pub fn network(mut self) -> Self {
        self.network = true;
        self
    }

    /// Adds `--no-optional-locks`, for read-only status commands.
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// Adds the fallback identity when git has none (commit-tree, update-ref).
    pub fn identity(mut self) -> Self {
        self.identity = true;
        self
    }

    /// Overrides the timeout.
    pub fn timeout(mut self, t: Duration) -> Self {
        self.timeout = Some(t);
        self
    }

    /// Runs the command and returns its output whatever the exit code.
    pub fn output(self) -> Result<Output, GitError> {
        let repo = self.repo;
        let name = self
            .args
            .first()
            .map(|a| a.to_string_lossy().into_owned())
            .unwrap_or_else(|| "git".into());
        let mut dir_arg = OsString::from("--git-dir=");
        dir_arg.push(&repo.git_dir);
        let mut prefix = vec![dir_arg];
        if self.read_only {
            prefix.push("--no-optional-locks".into());
        }
        let mut hooks = OsString::from("core.hooksPath=");
        hooks.push(&repo.opts.hooks_dir);
        let mut extra_config: Vec<OsString> = vec!["-c".into(), hooks];
        if self.identity {
            extra_config.extend(repo.identity_args()?);
        }
        let mut env = repo.non_interactive_env(self.network)?;
        if let Some(index) = &self.index_file {
            let index = exec::absolute(index)?;
            env.push(("GIT_INDEX_FILE".into(), index.into_os_string()));
            for c in ["core.splitIndex=false", "core.fsmonitor=false"] {
                extra_config.push("-c".into());
                extra_config.push(c.into());
            }
        }
        let timeout = self.timeout.unwrap_or(if self.network {
            repo.opts.network_timeout
        } else {
            repo.opts.local_timeout
        });
        let inv = repo.git.invocation(InvocationSpec {
            prefix,
            extra_config,
            args: self.args,
            env,
            cwd: Some(
                repo.opts
                    .work_dir
                    .clone()
                    .filter(|d| d.is_dir())
                    .unwrap_or_else(|| repo.git_dir.clone()),
            ),
            stdin: self.stdin,
            timeout,
            own_process_group: !repo.opts.interactive,
            name,
        });
        exec::run(inv)
    }

    /// Runs the command and requires exit code 0; otherwise [`GitError::Failed`] with git's
    /// stderr.
    pub fn run(self) -> Result<Output, GitError> {
        let name = self
            .args
            .first()
            .map(|a| a.to_string_lossy().into_owned())
            .unwrap_or_default();
        let out = self.output()?;
        if out.success() {
            Ok(out)
        } else {
            Err(failed(&name, &out))
        }
    }
}

pub(crate) fn failed(command: &str, out: &Output) -> GitError {
    GitError::Failed {
        command: command.to_string(),
        code: out.code,
        stderr: out.stderr_text(),
    }
}

/// Accepts only full ref names (`refs/...`) without characters that could be read as an
/// option or break a line-based protocol.
pub(crate) fn check_refname(refname: &str) -> Result<(), GitError> {
    let ok = refname.starts_with("refs/")
        && !refname.ends_with('/')
        && !refname.contains("..")
        && !refname.contains("//")
        && !refname
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "~^:?*[\\".contains(c));
    if ok {
        Ok(())
    } else {
        Err(GitError::InvalidInput(format!(
            "not a full ref name: {refname:?}"
        )))
    }
}

/// Accepts a branch name for `refs/heads/<branch>`.
pub(crate) fn check_branch(branch: &str) -> Result<(), GitError> {
    if branch.is_empty() || branch.starts_with('-') || branch.starts_with('/') {
        return Err(GitError::InvalidInput(format!(
            "not a branch name: {branch:?}"
        )));
    }
    check_refname(&format!("refs/heads/{branch}"))
}

/// Accepts a remote name (never an option, never a URL with spaces).
pub(crate) fn check_remote(remote: &str) -> Result<(), GitError> {
    if remote.is_empty()
        || remote.starts_with('-')
        || remote.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(GitError::InvalidInput(format!(
            "not a remote name: {remote:?}"
        )));
    }
    Ok(())
}

/// `refs/heads/<branch>`.
pub fn branch_ref(branch: &str) -> String {
    format!("refs/heads/{branch}")
}

/// `refs/remotes/<remote>/<branch>`, the remote-tracking ref `T` of runtime.md section 11.
pub fn tracking_ref(remote: &str, branch: &str) -> String {
    format!("refs/remotes/{remote}/{branch}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_cross_threads() {
        fn send_sync<T: Send + Sync>() {}
        send_sync::<Repo>();
        send_sync::<Git>();
        send_sync::<GitError>();
    }

    #[test]
    fn ref_names() {
        assert!(check_refname("refs/heads/matyan-data").is_ok());
        assert!(check_refname("refs/remotes/origin/matyan-data").is_ok());
        assert!(check_refname("matyan-data").is_err());
        assert!(check_refname("refs/heads/a b").is_err());
        assert!(check_refname("refs/heads/a..b").is_err());
        assert!(check_refname("refs/heads/a\n").is_err());
        assert!(check_branch("matyan-data").is_ok());
        assert!(check_branch("team/data").is_ok());
        assert!(check_branch("-x").is_err());
        assert!(check_branch("").is_err());
        assert!(check_remote("origin").is_ok());
        assert!(check_remote("--upload-pack=x").is_err());
        assert_eq!(tracking_ref("origin", "d"), "refs/remotes/origin/d");
    }
}
