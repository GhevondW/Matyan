//! Several simulated machines sharing a project through local bare git repos, with no network
//! (brief section 6). Each machine has its own `MATYAN_HOME`, its own clone of the code repo
//! (branch mode) or its own bare clone of the data repo (repo mode), its own replica and a test
//! clock. Git never reads the user's configuration: `HOME`, `XDG_CONFIG_HOME` and
//! `GIT_CONFIG_GLOBAL` point into the temp dir, for raw git commands and for the engine's git
//! alike (`OpenOptions::git_env`).
//!
//! Include it with `#[path = "common/machines.rs"] mod machines;`.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use matyan_core::Actor;
use matyan_engine::clock::system_now_ms;
use matyan_engine::{
    Engine, InitOptions, OpenOptions, Result, SyncOptions, SyncReport, TestClock, actor,
};
use matyan_store::{Env, Settings};
use tempfile::TempDir;

pub const PROJECT: &str = "demo";
pub const PREFIX: &str = "mt";
pub const BRANCH: &str = "matyan-data";

/// The temp dir, the git environment and the bare remote(s).
pub struct World {
    _tmp: TempDir,
    pub root: PathBuf,
    /// `sha1` or `sha256`.
    pub format: &'static str,
    /// The bare remote of the code repo (branch mode).
    pub code_remote: PathBuf,
    /// The bare data repo (repo mode).
    pub data_remote: PathBuf,
    env: Vec<(OsString, OsString)>,
    /// The common start time of every machine's clock.
    pub base_ms: u64,
}

/// One machine: a Matyan home, a manifest dir (a code clone), a clock.
#[derive(Clone)]
pub struct Machine {
    pub name: String,
    pub home: PathBuf,
    /// The manifest dir: the code repo clone.
    pub code: PathBuf,
    pub clock: TestClock,
    env: Vec<(OsString, OsString)>,
}

impl World {
    pub fn new(format: &'static str) -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = matyan_store::fsutil::canonicalize(tmp.path()).unwrap();
        let home = root.join("userhome");
        std::fs::create_dir_all(home.join(".config")).unwrap();
        let gitconfig = root.join("gitconfig");
        std::fs::write(&gitconfig, "[init]\n\tdefaultBranch = main\n").unwrap();
        let env: Vec<(OsString, OsString)> = vec![
            ("HOME".into(), home.clone().into()),
            ("USERPROFILE".into(), home.clone().into()),
            ("XDG_CONFIG_HOME".into(), home.join(".config").into()),
            ("GIT_CONFIG_GLOBAL".into(), gitconfig.into()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            ("GIT_AUTHOR_NAME".into(), "Test".into()),
            ("GIT_AUTHOR_EMAIL".into(), "test@example.invalid".into()),
            ("GIT_COMMITTER_NAME".into(), "Test".into()),
            ("GIT_COMMITTER_EMAIL".into(), "test@example.invalid".into()),
        ];
        let w = World {
            code_remote: root.join("code.git"),
            data_remote: root.join("data.git"),
            _tmp: tmp,
            root,
            format,
            env,
            base_ms: system_now_ms(),
        };
        let fmt = format!("--object-format={format}");
        w.git(&w.root, &["init", "-q", "--bare", &fmt, "code.git"]);
        w.git(&w.root, &["init", "-q", "--bare", &fmt, "data.git"]);
        w
    }

    /// Runs git with the isolated environment; panics on failure; returns stdout.
    pub fn git(&self, dir: &Path, args: &[&str]) -> String {
        let (code, out, err) = self.git_raw(dir, args);
        assert_eq!(code, 0, "git {args:?} in {} failed: {err}", dir.display());
        out
    }

    /// Runs git; returns (exit code, stdout, stderr).
    pub fn git_raw(&self, dir: &Path, args: &[&str]) -> (i32, String, String) {
        let mut c = Command::new("git");
        c.args(args)
            .current_dir(dir)
            .stdin(std::process::Stdio::null());
        for v in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
        ] {
            c.env_remove(v);
        }
        for (k, v) in &self.env {
            c.env(k, v);
        }
        let out = c.output().expect("git runs");
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// A machine whose manifest dir is `code` (nothing is created).
    pub fn machine_at(&self, name: &str, code: PathBuf) -> Machine {
        self.machine(name, code)
    }

    fn machine(&self, name: &str, code: PathBuf) -> Machine {
        Machine {
            name: name.into(),
            home: self.root.join(format!("home-{name}")),
            code,
            clock: TestClock::new(self.base_ms),
            env: self.env.clone(),
        }
    }

    /// Branch mode: machine 0 makes the code repo, runs `init`, commits the manifest and pushes
    /// `main`; the others clone it and trust the project. Nobody has synced yet, so every
    /// machine but the first starts with its own empty data branch (unrelated histories).
    pub fn branch_machines(&self, names: &[&str]) -> Vec<Machine> {
        let first = self.root.join(format!("code-{}", names[0]));
        let fmt = format!("--object-format={}", self.format);
        self.git(&self.root, &["init", "-q", &fmt, first.to_str().unwrap()]);
        std::fs::write(first.join("README.md"), "code\n").unwrap();
        self.git(&first, &["add", "README.md"]);
        self.git(&first, &["commit", "-q", "-m", "code: init"]);
        self.git(
            &first,
            &[
                "remote",
                "add",
                "origin",
                self.code_remote.to_str().unwrap(),
            ],
        );
        let m0 = self.machine(names[0], first.clone());
        m0.init("branch:matyan-data");
        self.git(&first, &["add", ".matyan.toml"]);
        self.git(&first, &["commit", "-q", "-m", "Connect to Matyan"]);
        self.git(&first, &["push", "-q", "origin", "main"]);
        let mut out = vec![m0];
        for n in &names[1..] {
            out.push(self.clone_machine(n));
        }
        out
    }

    /// Another branch-mode machine: a fresh clone of the code repo, opened and trusted.
    pub fn clone_machine(&self, name: &str) -> Machine {
        let dir = self.root.join(format!("code-{name}"));
        self.git(
            &self.root,
            &[
                "clone",
                "-q",
                self.code_remote.to_str().unwrap(),
                dir.to_str().unwrap(),
            ],
        );
        let m = self.machine(name, dir);
        m.human().trust().unwrap();
        m
    }

    /// Repo mode: each machine has its own code dir holding a pointer manifest to
    /// `repo:<data remote>#<path>`. Machine 0 runs `init` (the data repo is empty) and the
    /// first sync; the others copy the manifest, open (bare clone) and trust.
    pub fn repo_machines(&self, names: &[&str], path: &str, project: &str) -> Vec<Machine> {
        let data = format!("repo:{}#{path}", self.data_remote.display());
        let mut out = Vec::new();
        for (i, n) in names.iter().enumerate() {
            // The pointer manifest sits in a code repo of its own.
            let dir = self.root.join(format!("code-{n}-{project}"));
            let fmt = format!("--object-format={}", self.format);
            self.git(&self.root, &["init", "-q", &fmt, dir.to_str().unwrap()]);
            std::fs::write(dir.join("README.md"), "code\n").unwrap();
            self.git(&dir, &["add", "README.md"]);
            self.git(&dir, &["commit", "-q", "-m", "code: init"]);
            let m = self.machine(n, dir);
            if i == 0 {
                m.init_project(&data, project);
                m.sync().expect("first sync");
            } else {
                let manifest = out
                    .first()
                    .map(|m0: &Machine| m0.code.join(".matyan.toml"))
                    .unwrap();
                std::fs::copy(manifest, m.code.join(".matyan.toml")).unwrap();
                m.human().trust().unwrap();
            }
            out.push(m);
        }
        out
    }
}

impl Machine {
    pub fn env(&self) -> Env {
        Env {
            matyan_home: Some(self.home.clone()),
            matyan_machine: Some(self.name.clone()),
            matyan_human: Some(format!("{}-human", self.name)),
            ..Env::default()
        }
    }

    pub fn settings(&self) -> Settings {
        Settings::load(&self.home, &self.env()).unwrap()
    }

    pub fn options(&self, actor: Option<Actor>) -> OpenOptions {
        let mut o = OpenOptions::with_env(&self.code, self.env());
        o.actor = actor;
        o.clock = Arc::new(self.clock.clone());
        o.git_env = self.env.clone();
        o.views = false;
        o
    }

    pub fn init(&self, data: &str) {
        self.init_project(data, PROJECT);
    }

    pub fn init_project(&self, data: &str, project: &str) {
        let (_e, report) = Engine::init(
            InitOptions {
                project: Some(project.into()),
                prefix: Some(PREFIX.into()),
                data: Some(data.into()),
                dir: Some(self.code.clone()),
            },
            self.options(None),
        )
        .expect("init");
        assert_eq!(report.project, project);
    }

    pub fn try_open(&self, actor: Option<Actor>) -> Result<Engine> {
        Engine::open(self.options(actor))
    }

    /// The human, opened even when the data is invalid (for `doctor`).
    pub fn human_blocked(&self) -> Engine {
        let mut o = self.options(None);
        o.allow_blocked = true;
        Engine::open(o).expect("open blocked")
    }

    /// The human of this machine.
    pub fn human(&self) -> Engine {
        self.try_open(None).expect("open")
    }

    /// An agent session `<machine>/<name>#<session>`.
    pub fn agent(&self, name: &str, session: &str) -> Engine {
        let a = actor::agent_actor(&self.settings(), Some(name), Some(session), None);
        self.try_open(Some(a)).expect("open")
    }

    pub fn sync(&self) -> Result<SyncReport> {
        self.human().sync(&SyncOptions::default())
    }

    pub fn sync_with(&self, opts: &SyncOptions) -> Result<SyncReport> {
        self.human().sync(opts)
    }

    /// The canonical dump of the fold of every change this machine has (format.md section 8),
    /// and the same built from the index's stored ticket states.
    pub fn dumps(&self) -> (String, String) {
        let e = self.human();
        let changes = e.index().all_changes().unwrap();
        let fold = matyan_core::dump::dump_text(&matyan_core::fold::fold(&changes));
        let mut tickets = BTreeMap::new();
        for id in e.index().ticket_ids().unwrap() {
            let t = e.index().get_ticket(&id).unwrap().unwrap();
            if t.exists {
                tickets.insert(id.to_string(), matyan_core::dump::dump_ticket(&t));
            }
        }
        let indexed =
            matyan_core::canonical::to_canonical_string(&serde_json::json!(tickets)).unwrap();
        (fold, indexed)
    }

    /// The change IDs this machine has.
    pub fn change_ids(&self) -> BTreeSet<String> {
        self.human()
            .index()
            .all_changes()
            .unwrap()
            .into_iter()
            .map(|c| c.id.to_string())
            .collect()
    }

    /// The op files of the data dir (project-relative paths and bytes).
    pub fn data_files(&self) -> BTreeMap<String, Vec<u8>> {
        let e = self.human();
        let dir = e.locations().project_dir.clone();
        matyan_store::changes::list_ops(&dir)
            .unwrap()
            .files
            .into_iter()
            .map(|f| {
                let b = std::fs::read(&f.path).unwrap();
                (f.rel_path, b)
            })
            .collect()
    }

    /// The git dir that holds the data branch.
    pub fn git_dir(&self) -> PathBuf {
        self.human().locations().git_dir.clone().unwrap()
    }

    /// The data branch's tip on this machine.
    pub fn tip(&self, world: &World, branch: &str) -> String {
        world
            .git(
                &self.git_dir(),
                &["rev-parse", &format!("refs/heads/{branch}")],
            )
            .trim()
            .to_string()
    }
}

/// Asserts that every machine has the same changes, files and folded state.
pub fn assert_converged(machines: &[Machine]) {
    let first = &machines[0];
    let ids = first.change_ids();
    let files = first.data_files();
    let (fold, indexed) = first.dumps();
    assert_eq!(fold, first.dumps().0);
    for m in &machines[1..] {
        assert_eq!(
            m.change_ids(),
            ids,
            "changes differ: {} vs {}",
            first.name,
            m.name
        );
        assert_eq!(
            m.data_files(),
            files,
            "data dirs differ: {} vs {}",
            first.name,
            m.name
        );
        let (f, i) = m.dumps();
        assert_eq!(f, fold, "fold dumps differ: {} vs {}", first.name, m.name);
        assert_eq!(
            i, indexed,
            "index states differ: {} vs {}",
            first.name, m.name
        );
    }
}

/// A small deterministic PRNG (xorshift64*).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.max(1))
    }

    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    pub fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            let j = self.below(i + 1);
            v.swap(i, j);
        }
    }
}
