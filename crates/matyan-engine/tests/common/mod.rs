//! Shared fixture for the engine tests: a temp Matyan home, a temp project in `dir:` (or
//! `branch:`) mode, a test clock, and human and agent engines.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

use matyan_core::Actor;
use matyan_engine::actor;
use matyan_engine::clock::system_now_ms;
use matyan_engine::{Engine, InitOptions, OpenOptions, TestClock};
use matyan_store::{Env, Settings};
use tempfile::TempDir;

pub struct Fixture {
    pub tmp: TempDir,
    /// `MATYAN_HOME`.
    pub home: PathBuf,
    /// The manifest directory.
    pub root: PathBuf,
    pub clock: TestClock,
    pub machine: String,
}

pub fn env_for(home: &Path, machine: &str, human: &str) -> Env {
    Env {
        matyan_home: Some(home.to_path_buf()),
        matyan_machine: Some(machine.to_string()),
        matyan_human: Some(human.to_string()),
        ..Env::default()
    }
}

/// An empty git config file, for `GIT_CONFIG_GLOBAL` (portable, unlike `/dev/null`).
pub fn empty_gitconfig() -> PathBuf {
    let p = std::env::temp_dir().join(format!("matyan-test-gitconfig-{}", std::process::id()));
    if !p.exists() {
        std::fs::write(&p, "").unwrap();
    }
    p
}

/// Copies a directory tree (a portable `cp -R`).
pub fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// A git command in `dir` with an isolated config.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", empty_gitconfig())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

impl Fixture {
    /// A new `dir:` project named `demo` with prefix `mt`, initialized by the human `alice` on
    /// machine `laptop`.
    pub fn dir_mode() -> Fixture {
        Self::with_data("dir:.matyan-data")
    }

    /// A new `branch:matyan-data` project in a fresh git repo.
    pub fn branch_mode() -> Fixture {
        let f = Self::bare();
        git(&f.root, &["init", "-q", "-b", "main"]);
        f.init("branch:matyan-data");
        f
    }

    pub fn with_data(data: &str) -> Fixture {
        let f = Self::bare();
        f.init(data);
        f
    }

    fn bare() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let base = matyan_store::fsutil::canonicalize(tmp.path()).unwrap();
        let home = base.join("home");
        let root = base.join("demo");
        std::fs::create_dir_all(&root).unwrap();
        Fixture {
            tmp,
            home,
            root,
            clock: TestClock::new(system_now_ms()),
            machine: "laptop".into(),
        }
    }

    fn init(&self, data: &str) {
        let opts = self.options(None);
        let (_engine, report) = Engine::init(
            InitOptions {
                project: Some("demo".into()),
                prefix: Some("mt".into()),
                data: Some(data.into()),
                dir: None,
            },
            opts,
        )
        .expect("init");
        assert_eq!(report.project, "demo");
    }

    pub fn env(&self) -> Env {
        env_for(&self.home, &self.machine, "alice")
    }

    pub fn settings(&self) -> Settings {
        Settings::load(&self.home, &self.env()).unwrap()
    }

    pub fn options(&self, actor: Option<Actor>) -> OpenOptions {
        let mut o = OpenOptions::with_env(&self.root, self.env());
        o.actor = actor;
        o.clock = std::sync::Arc::new(self.clock.clone());
        o
    }

    pub fn open_as(&self, actor: Option<Actor>) -> Engine {
        Engine::open(self.options(actor)).expect("open")
    }

    /// The human `alice`.
    pub fn human(&self) -> Engine {
        self.open_as(None)
    }

    /// An agent session `laptop/<name>#<session>`.
    pub fn agent(&self, name: &str, session: &str) -> Engine {
        let a = actor::agent_actor(&self.settings(), Some(name), Some(session), None);
        self.open_as(Some(a))
    }

    /// The data dir (where `ops/` lives).
    pub fn data_dir(&self) -> PathBuf {
        let e = self.human();
        e.locations().project_dir.clone()
    }

    /// Every change file under `ops/`, as JSON values, sorted by path.
    pub fn change_files(&self) -> Vec<(String, serde_json::Value)> {
        let dir = self.data_dir();
        let listing = matyan_store::changes::list_ops(&dir).unwrap();
        listing
            .files
            .iter()
            .map(|f| {
                let bytes = std::fs::read(&f.path).unwrap();
                (f.rel_path.clone(), serde_json::from_slice(&bytes).unwrap())
            })
            .collect()
    }
}
