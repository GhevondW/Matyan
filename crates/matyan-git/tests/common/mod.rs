//! Test harness: an isolated git environment (no user config is read or touched), local
//! bare remotes, and "machines" that run the sync of runtime.md section 10 with this
//! crate's steps. `Machine::sync` doubles as a reference for how the engine assembles them.

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use matyan_git::{
    BranchSource, CommitOutcome, CommitRequest, DataBranch, FetchOutcome, Git, GitError,
    IndexRecord, MergeOutcome, MergeRequest, ObjectFormat, ObjectId, PushKind, PushOutcome,
    Rejection, Repo, RepoOptions, branch_ref, is_dot_file, is_op_path,
};

/// The data branch used by branch-mode tests.
pub const BRANCH: &str = "matyan-data";

/// Variables that would point git at another repository; removed from every raw git call.
const LOCAL_VARS: &[&str] = &[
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

/// Runs a test body for both object formats, as `<name>::sha1` and `<name>::sha256`.
#[macro_export]
macro_rules! both_formats {
    ($($name:ident),* $(,)?) => {
        $(
            mod $name {
                #[test]
                fn sha1() {
                    super::$name(matyan_git::ObjectFormat::Sha1)
                }
                #[test]
                fn sha256() {
                    super::$name(matyan_git::ObjectFormat::Sha256)
                }
            }
        )*
    };
}

/// A temp dir with its own HOME and global git config.
pub struct TestEnv {
    _tmp: tempfile::TempDir,
    pub root: PathBuf,
    pub format: ObjectFormat,
    pub git: Git,
    env: Vec<(String, OsString)>,
}

impl TestEnv {
    pub fn new(format: ObjectFormat) -> TestEnv {
        Self::with_identity(format, true)
    }

    /// `identity = false` leaves git without any user name or email.
    pub fn with_identity(format: ObjectFormat, identity: bool) -> TestEnv {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(tmp.path()).expect("canonicalize");
        let root = strip_verbatim(root);
        let home = root.join("home");
        std::fs::create_dir_all(home.join(".config")).unwrap();
        let global = root.join("gitconfig");
        std::fs::write(&global, "[init]\n\tdefaultBranch = main\n").unwrap();
        let mut env: Vec<(String, OsString)> = vec![
            ("HOME".into(), home.clone().into()),
            ("USERPROFILE".into(), home.clone().into()),
            ("XDG_CONFIG_HOME".into(), home.join(".config").into()),
            ("GIT_CONFIG_GLOBAL".into(), global.into()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            ("GIT_ADVICE".into(), "0".into()),
        ];
        if identity {
            for (k, v) in [
                ("GIT_AUTHOR_NAME", "Test User"),
                ("GIT_AUTHOR_EMAIL", "test@example.invalid"),
                ("GIT_COMMITTER_NAME", "Test User"),
                ("GIT_COMMITTER_EMAIL", "test@example.invalid"),
            ] {
                env.push((k.into(), v.into()));
            }
        }
        let mut b = Git::builder("git");
        for (k, v) in &env {
            b = b.env(k, v);
        }
        let git = b.build().expect("git >= 2.31 must be installed");
        TestEnv {
            _tmp: tmp,
            root,
            format,
            git,
            env,
        }
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    /// A [`Git`] with this environment plus extra variables.
    pub fn git_with(&self, extra: &[(&str, &str)]) -> Git {
        let mut b = Git::builder("git");
        for (k, v) in &self.env {
            b = b.env(k, v);
        }
        for (k, v) in extra {
            b = b.env(k, v);
        }
        b.build().unwrap()
    }

    /// A git command with the isolated environment.
    pub fn raw_command(&self, cwd: &Path, args: &[&str]) -> Command {
        let mut c = Command::new("git");
        c.args(args).current_dir(cwd);
        for v in LOCAL_VARS {
            c.env_remove(v);
        }
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c
    }

    /// Runs git and returns (exit code, stdout, stderr).
    pub fn raw(&self, cwd: &Path, args: &[&str]) -> (i32, String, String) {
        let out = self
            .raw_command(cwd, args)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("run git");
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// Runs git, asserts success, returns stdout without the trailing newline.
    pub fn ok(&self, cwd: &Path, args: &[&str]) -> String {
        let (code, out, err) = self.raw(cwd, args);
        assert_eq!(code, 0, "git {args:?} in {} failed: {err}", cwd.display());
        out.trim_end().to_string()
    }

    pub fn set_global(&self, key: &str, value: &str) {
        self.ok(&self.root, &["config", "--global", key, value]);
    }

    pub fn fmt_arg(&self) -> String {
        format!("--object-format={}", self.format.name())
    }

    /// `git init --bare --object-format=<f> <name>`.
    pub fn bare_remote(&self, name: &str) -> PathBuf {
        let dir = self.root.join(name);
        let fmt = self.fmt_arg();
        self.ok(&self.root, &["init", "-q", "--bare", &fmt, &s(&dir)]);
        dir
    }

    /// A code repo with one commit on `main`, pushed to `remote` as `origin` if given.
    pub fn code_repo(&self, name: &str, remote: Option<&Path>) -> PathBuf {
        let dir = self.root.join(name);
        let fmt = self.fmt_arg();
        self.ok(&self.root, &["init", "-q", &fmt, &s(&dir)]);
        std::fs::write(dir.join("README.md"), "hello\n").unwrap();
        self.ok(&dir, &["add", "README.md"]);
        self.ok(&dir, &["commit", "-q", "-m", "code: init"]);
        if let Some(r) = remote {
            self.ok(&dir, &["remote", "add", "origin", &s(r)]);
            self.ok(&dir, &["push", "-q", "origin", "main"]);
        }
        dir
    }

    /// `git clone -q [extra...] <remote> <name>`.
    pub fn clone(&self, remote: &Path, name: &str, extra: &[&str]) -> PathBuf {
        let dir = self.root.join(name);
        let (r, d) = (s(remote), s(&dir));
        let mut args = vec!["clone", "-q"];
        args.extend_from_slice(extra);
        args.push(&r);
        args.push(&d);
        self.ok(&self.root, &args);
        dir
    }

    pub fn opts(&self, lock_dir: &Path, machine: &str) -> RepoOptions {
        RepoOptions::new(lock_dir.join("no-hooks"))
            .machine(machine)
            .local_timeout(Duration::from_secs(60))
            .network_timeout(Duration::from_secs(60))
    }

    /// Writes an executable hook script into `<git dir>/hooks/<name>`.
    pub fn hook(&self, git_dir: &Path, name: &str, body: &str) {
        let hooks = git_dir.join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let path = hooks.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        make_executable(&path);
    }
}

/// A path as a `&str`-able string.
pub fn s(p: &Path) -> String {
    p.to_str().expect("UTF-8 test path").to_string()
}

/// Drops Windows' `\\?\` prefix, which git does not understand.
fn strip_verbatim(p: PathBuf) -> PathBuf {
    let text = p.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => p,
    }
}

#[cfg(unix)]
pub fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(not(unix))]
pub fn make_executable(_path: &Path) {}

/// A path usable inside a `/bin/sh` script on every platform.
pub fn sh_path(p: &Path) -> String {
    p.display().to_string().replace('\\', "/")
}

/// A deterministic 32-hex "change ID" (FNV-1a, 128 bit) for test file names.
pub fn fake_id(seed: &str) -> String {
    let mut h: u128 = 0x6c62272e07bb014262b821756295c58d;
    for b in seed.bytes() {
        h ^= u128::from(b);
        h = h.wrapping_mul(0x0000000001000000000000000000013B);
    }
    format!("{h:032x}")
}

/// The tree path of a change file: `[<project>/]ops/2026-12/<stamp>-0-<id>.json`.
pub fn change_path(project: &str, seed: &str) -> String {
    let prefix = if project.is_empty() {
        String::new()
    } else {
        format!("{project}/")
    };
    format!(
        "{prefix}ops/2026-12/20261220T000112004Z-0-{}.json",
        fake_id(seed)
    )
}

/// What the test "validator" accepts: JSON-looking bytes with a final LF, no CR, and no
/// `INVALID` marker. (Real validation is format.md section 4.3, done by the engine.)
pub fn looks_valid(bytes: &[u8]) -> bool {
    bytes.starts_with(b"{")
        && bytes.ends_with(b"}\n")
        && !bytes.contains(&b'\r')
        && !bytes.windows(7).any(|w| w == b"INVALID")
}

/// Reads every file under `dir` (relative `/` paths), skipping `skip` names at any depth.
pub fn read_tree(dir: &Path, skip: &[&str]) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, skip: &[&str], out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd {
            let e = e.unwrap();
            let name = e.file_name().to_string_lossy().into_owned();
            if skip.contains(&name.as_str()) {
                continue;
            }
            let p = e.path();
            if e.file_type().unwrap().is_dir() {
                walk(base, &p, skip, out);
            } else {
                let rel = p
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, std::fs::read(&p).unwrap_or_default());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, skip, &mut out);
    out
}

/// How a test sync failed.
#[derive(Debug)]
pub enum SyncError {
    Gate(Vec<Rejection>),
    InvalidBlobs(Vec<String>),
    Refused { reason: String, stderr: String },
    KeptChanging,
    Git(GitError),
}

impl From<GitError> for SyncError {
    fn from(e: GitError) -> Self {
        SyncError::Git(e)
    }
}

/// What a test sync did.
#[derive(Debug, Default)]
pub struct SyncReport {
    pub committed: usize,
    pub received: Vec<String>,
    pub pushed: usize,
    pub push: Option<PushKind>,
    pub attempts: u32,
    pub merge: Option<String>,
    pub rewritten: bool,
}

/// One replica: a git dir, a data dir and a lock dir.
pub struct Machine {
    pub name: String,
    pub repo: Repo,
    pub data_dir: PathBuf,
    pub lock_dir: PathBuf,
    pub branch: String,
    pub remote: Option<String>,
    pub init: Option<DataBranch>,
}

impl Machine {
    /// Branch mode in the code repo at `code_dir` (runtime.md sections 2 and 12): `<G>` from
    /// `--git-common-dir`, state under `<G>/matyan/`.
    pub fn branch_mode(env: &TestEnv, code_dir: &Path, name: &str) -> Machine {
        let g = env.git.common_dir(code_dir).expect("common dir");
        let lock_dir = g.join("matyan").join("state");
        let data_dir = g.join("matyan").join("data");
        std::fs::create_dir_all(&lock_dir).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let repo = Repo::open(&env.git, &g, env.opts(&lock_dir, name)).expect("open");
        let choice = repo.choose_remote(BRANCH).unwrap();
        let mut m = Machine {
            name: name.to_string(),
            repo,
            data_dir,
            lock_dir,
            branch: BRANCH.to_string(),
            remote: choice.remote,
            init: None,
        };
        let msg = format!("matyan: init project demo ({name})");
        let db = m
            .repo
            .ensure_data_branch(&m.branch, m.remote.as_deref(), &msg)
            .expect("ensure data branch");
        m.init = Some(db);
        m.reconcile();
        m
    }

    /// Repo mode (runtime.md section 12): a bare clone into `<root>/<name>/repos/h/git`.
    pub fn repo_mode(env: &TestEnv, url: &Path, name: &str) -> Machine {
        let base = env.root.join(name).join("repos").join("h");
        let git_dir = base.join("git");
        let data_dir = base.join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let repo = env
            .git
            .clone_bare(&s(url), &git_dir, env.opts(&base, name))
            .expect("clone --bare");
        let branch = repo.head_branch().unwrap().expect("HEAD names a branch");
        repo.fetch_branch("origin", &branch).expect("first fetch");
        let m = Machine {
            name: name.to_string(),
            repo,
            data_dir,
            lock_dir: base,
            branch,
            remote: Some("origin".into()),
            init: None,
        };
        if m.tip().is_some() {
            m.reconcile();
        }
        m
    }

    pub fn index_file(&self) -> PathBuf {
        self.lock_dir.join("data.index")
    }

    pub fn branch_ref(&self) -> String {
        branch_ref(&self.branch)
    }

    pub fn tip(&self) -> Option<ObjectId> {
        self.repo.resolve_ref(&self.branch_ref()).unwrap()
    }

    pub fn materialized(&self) -> Option<ObjectId> {
        std::fs::read_to_string(self.lock_dir.join("materialized"))
            .ok()
            .map(|s| ObjectId::parse(s.trim()).unwrap())
    }

    fn set_materialized(&self, id: &ObjectId) {
        std::fs::write(self.lock_dir.join("materialized"), format!("{id}\n")).unwrap();
    }

    /// Writes a change file into the data dir; returns its tree path.
    pub fn write_change(&self, project: &str, seed: &str) -> String {
        let rel = change_path(project, seed);
        let body = format!("{{\"machine\":\"{}\",\"seed\":\"{seed}\"}}\n", self.name);
        self.write_file(&rel, body.as_bytes());
        rel
    }

    pub fn write_file(&self, rel: &str, bytes: &[u8]) {
        let p = self.file(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    pub fn file(&self, rel: &str) -> PathBuf {
        let mut p = self.data_dir.clone();
        for seg in rel.split('/') {
            p.push(seg);
        }
        p
    }

    /// Op files in the data dir (what P-commit's step 4 calls "files").
    pub fn data_files(&self) -> BTreeSet<String> {
        read_tree(&self.data_dir, &[])
            .into_keys()
            .filter(|p| is_op_path(p) && !is_dot_file(p))
            .collect()
    }

    /// Every blob path in the branch tip.
    pub fn tree_paths(&self) -> BTreeSet<String> {
        match self.tip() {
            Some(t) => self
                .repo
                .list_tree(&t)
                .unwrap()
                .into_iter()
                .map(|e| e.path)
                .collect(),
            None => BTreeSet::new(),
        }
    }

    /// The tip's tree ID.
    pub fn tree_id(&self) -> ObjectId {
        let t = self.tip().expect("tip");
        let spec = format!("{t}^{{tree}}");
        let out = self.repo.command(["rev-parse", &spec]).run().unwrap();
        ObjectId::parse(out.stdout_text().trim()).unwrap()
    }

    /// P-reconcile (runtime.md section 9.4): writes every op file of the tip that the data
    /// dir lacks. Returns the paths written.
    pub fn reconcile(&self) -> Vec<String> {
        let Some(tip) = self.tip() else {
            return Vec::new();
        };
        let m = self.materialized();
        if m.as_ref() == Some(&tip) {
            return Vec::new();
        }
        let changes = self.repo.changes(m.as_ref(), &tip).unwrap();
        assert!(
            changes.is_clean(),
            "data branch changed outside Matyan: {:?}",
            changes.rejected
        );
        let ids: Vec<ObjectId> = changes.additions.iter().map(|a| a.blob.clone()).collect();
        let mut written = Vec::new();
        for (blob, add) in self.repo.blobs(&ids).zip(&changes.additions) {
            let blob = blob.unwrap();
            assert!(looks_valid(&blob.data), "invalid blob at {}", add.path);
            let p = self.file(&add.path);
            if let Ok(existing) = std::fs::read(&p) {
                assert_eq!(existing, blob.data, "different file at {}", add.path);
                continue;
            }
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            let tmp =
                p.with_file_name(format!(".{}.tmp", p.file_name().unwrap().to_string_lossy()));
            std::fs::write(&tmp, &blob.data).unwrap();
            std::fs::rename(&tmp, &p).unwrap();
            written.push(add.path.clone());
        }
        self.set_materialized(&tip);
        written
    }

    /// P-commit (runtime.md section 9.4). Returns the new commit and the number of files.
    pub fn commit_pending(&self) -> Option<(ObjectId, usize)> {
        for _ in 0..3 {
            let old = self.tip();
            if self.materialized() != old {
                self.reconcile();
            }
            let index = self.repo.scratch_index(self.index_file());
            index.reset(old.as_ref()).unwrap();
            let tracked: HashSet<String> = index.paths().unwrap().into_iter().collect();
            let pending: Vec<String> = self
                .data_files()
                .into_iter()
                .filter(|p| !tracked.contains(p))
                .collect();
            if pending.is_empty() {
                return None;
            }
            for p in &pending {
                assert!(looks_valid(&std::fs::read(self.file(p)).unwrap()));
            }
            let abs: Vec<PathBuf> = pending.iter().map(|p| self.file(p)).collect();
            let ids = self.repo.hash_files(&abs, true).unwrap();
            let records: Vec<IndexRecord> = pending
                .iter()
                .zip(ids)
                .map(|(p, id)| IndexRecord::file(p.clone(), id))
                .collect();
            let message = format!("matyan: {} changes from {}", records.len(), self.name);
            let out = self
                .repo
                .commit_records(&CommitRequest {
                    branch: &self.branch,
                    index_file: &self.index_file(),
                    parent: old.as_ref(),
                    records: &records,
                    message: &message,
                })
                .unwrap();
            match out {
                CommitOutcome::Committed { commit } => {
                    self.set_materialized(&commit);
                    return Some((commit, records.len()));
                }
                CommitOutcome::RefMoved { .. } => continue,
            }
        }
        panic!("the data branch kept moving");
    }

    /// Repo mode: commits `<project>/.gitattributes` if the branch lacks it (runtime.md
    /// section 12, repo mode step 3).
    pub fn add_project(&self, project: &str) {
        let tip = self.tip();
        let attrs = format!("{project}/{}", matyan_git::ATTRIBUTES_FILE);
        if self.tree_paths().contains(&attrs) {
            return;
        }
        let blob = self
            .repo
            .hash_bytes(matyan_git::ATTRIBUTES_CONTENT, true)
            .unwrap();
        let out = self
            .repo
            .commit_records(&CommitRequest {
                branch: &self.branch,
                index_file: &self.index_file(),
                parent: tip.as_ref(),
                records: &[IndexRecord::file(attrs, blob)],
                message: &format!("matyan: init project {project}"),
            })
            .unwrap();
        let CommitOutcome::Committed { commit } = out else {
            panic!("branch moved")
        };
        // Only a non-op path was added, so the data dir is still complete.
        if tip.is_none() || self.materialized() == tip {
            self.set_materialized(&commit);
        }
    }

    /// S3 + S4 once: fetch, gate, validate, merge, reconcile. Returns `R`, if the remote has
    /// the branch.
    pub fn fetch_and_merge(&self, report: &mut SyncReport) -> Result<Option<ObjectId>, SyncError> {
        let remote = self.remote.as_deref().expect("remote");
        let r = match self.repo.fetch_branch(remote, &self.branch)? {
            FetchOutcome::Fetched { tip, rewritten, .. } => {
                report.rewritten |= rewritten;
                tip
            }
            FetchOutcome::NoRemoteBranch => return Ok(None),
        };
        let Some(h) = self.tip() else {
            // Repo mode before the first local commit: take the remote's branch.
            let created =
                self.repo
                    .update_ref(&self.branch_ref(), &r, None, "matyan: init from remote")?;
            assert_eq!(created, matyan_git::RefUpdate::Updated);
            report.received.extend(self.reconcile());
            return Ok(Some(r));
        };
        let incoming = self.repo.inspect_incoming(&h, &r)?;
        if !incoming.is_clean() {
            return Err(SyncError::Gate(incoming.changes.rejected.clone()));
        }
        let ids: Vec<ObjectId> = incoming
            .changes
            .additions
            .iter()
            .map(|a| a.blob.clone())
            .collect();
        let mut bad = Vec::new();
        for (blob, add) in self.repo.blobs(&ids).zip(&incoming.changes.additions) {
            if !looks_valid(&blob?.data) {
                bad.push(add.path.clone());
            }
        }
        if !bad.is_empty() {
            return Err(SyncError::InvalidBlobs(bad));
        }
        let message = format!("matyan: merge {remote}/{}", self.branch);
        let out = self.repo.merge_incoming(&MergeRequest {
            branch: &self.branch,
            index_file: &self.index_file(),
            incoming: &incoming,
            apply_non_op: true,
            message: &message,
        })?;
        let word = match &out {
            MergeOutcome::UpToDate => "up-to-date",
            MergeOutcome::FastForward { .. } => "fast-forward",
            MergeOutcome::Merged { .. } => "merged",
            MergeOutcome::RefMoved { .. } => panic!("branch moved during merge"),
        };
        report.merge = Some(word.to_string());
        report.received.extend(self.reconcile());
        Ok(Some(r))
    }

    /// The whole sync, S2–S5 (runtime.md section 10), without locks (each test drives its
    /// machines from one thread).
    pub fn sync(&self) -> Result<SyncReport, SyncError> {
        let mut report = SyncReport::default();
        if let Some((_, n)) = self.commit_pending() {
            report.committed = n;
        }
        let Some(remote) = self.remote.clone() else {
            return Ok(report);
        };
        loop {
            report.attempts += 1;
            let r = self.fetch_and_merge(&mut report)?;
            let Some(h2) = self.tip() else {
                return Ok(report);
            };
            if r.as_ref() == Some(&h2) {
                return Ok(report);
            }
            match self.repo.push_branch(&remote, &h2, &self.branch)? {
                PushOutcome::Pushed {
                    kind,
                    tracking_updated,
                } => {
                    assert!(tracking_updated);
                    report.pushed = self.repo.op_additions(r.as_ref(), &h2)?.len();
                    report.push = Some(kind);
                    return Ok(report);
                }
                PushOutcome::Behind { .. } if report.attempts < 5 => {
                    std::thread::sleep(Duration::from_millis(20 * u64::from(report.attempts)));
                }
                PushOutcome::Behind { .. } => return Err(SyncError::KeptChanging),
                PushOutcome::Refused { reason, stderr } => {
                    return Err(SyncError::Refused { reason, stderr });
                }
            }
        }
    }
}

/// Asserts that both machines ended with identical branch trees and data dirs.
pub fn assert_converged(a: &Machine, b: &Machine) {
    assert_eq!(a.tree_id(), b.tree_id(), "trees differ");
    assert_eq!(a.tree_paths(), b.tree_paths());
    assert_eq!(a.data_files(), b.data_files(), "data dirs differ");
    let tree_ops: BTreeSet<String> = a
        .tree_paths()
        .into_iter()
        .filter(|p| is_op_path(p))
        .collect();
    assert_eq!(
        a.data_files(),
        tree_ops,
        "data dir is not the tree's op files"
    );
}

pub fn source(m: &Machine) -> BranchSource {
    m.init.as_ref().expect("branch mode").source
}
