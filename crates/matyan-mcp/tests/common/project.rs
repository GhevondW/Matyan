//! A real temp project in `dir:` mode with its own Matyan home, a test clock, and the engines
//! and MCP servers that work on it.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use matyan_engine::clock::system_now_ms;
use matyan_engine::{ActorEnv, Engine, InitOptions, OpenOptions, TestClock, actor};
use matyan_mcp::EngineBackend;
use matyan_store::{Env, Settings};
use tempfile::TempDir;

use super::client::Client;

pub const MACHINE: &str = "laptop";
pub const HUMAN_NAME: &str = "ghevond";
/// The human's actor ID.
pub const HUMAN: &str = "laptop/ghevond";

pub struct Project {
    pub tmp: TempDir,
    /// `MATYAN_HOME`.
    pub home: PathBuf,
    /// The manifest directory.
    pub root: PathBuf,
    pub clock: TestClock,
}

pub fn env_for(home: &Path) -> Env {
    Env {
        matyan_home: Some(home.to_path_buf()),
        matyan_machine: Some(MACHINE.to_string()),
        matyan_human: Some(HUMAN_NAME.to_string()),
        ..Env::default()
    }
}

impl Project {
    /// A directory with a Matyan home and no project yet.
    pub fn empty() -> Project {
        let tmp = tempfile::tempdir().unwrap();
        let base = matyan_store::fsutil::canonicalize(tmp.path()).unwrap();
        let home = base.join("home");
        let root = base.join("matyan");
        std::fs::create_dir_all(&root).unwrap();
        Project {
            tmp,
            home,
            root,
            clock: TestClock::new(system_now_ms()),
        }
    }

    /// A new `dir:` project `matyan` with prefix `mt`, made (and so trusted) by the human.
    pub fn dir_mode() -> Project {
        let p = Project::empty();
        p.init();
        p
    }

    pub fn init(&self) {
        Engine::init(
            InitOptions {
                project: Some("matyan".into()),
                prefix: Some("mt".into()),
                data: Some("dir:.matyan-data".into()),
                dir: None,
            },
            self.options(),
        )
        .expect("init");
    }

    pub fn env(&self) -> Env {
        env_for(&self.home)
    }

    pub fn settings(&self) -> Settings {
        Settings::load(&self.home, &self.env()).unwrap()
    }

    /// Open options as a test process would use them.
    pub fn options(&self) -> OpenOptions {
        let mut o = OpenOptions::with_env(&self.root, self.env());
        o.clock = std::sync::Arc::new(self.clock.clone());
        o
    }

    /// The human.
    pub fn human(&self) -> Engine {
        Engine::open(self.options()).expect("open")
    }

    /// An engine writing as the agent `laptop/<name>#<session>`.
    pub fn agent(&self, name: &str, session: &str) -> Engine {
        let a = actor::agent_actor(&self.settings(), Some(name), Some(session), None);
        let mut o = self.options();
        o.actor = Some(a);
        Engine::open(o).expect("open")
    }

    /// The MCP backend of one agent session.
    pub fn backend(&self, actor_env: ActorEnv) -> EngineBackend {
        let root = self.root.clone();
        let home = self.home.clone();
        let clock = self.clock.clone();
        EngineBackend::new(
            Box::new(move || {
                let mut o = OpenOptions::with_env(&root, env_for(&home));
                o.clock = std::sync::Arc::new(clock.clone());
                Ok(o)
            }),
            actor_env,
        )
    }

    /// An initialized MCP client of a session with `MATYAN_SESSION=<session>`.
    pub async fn client(&self, client_name: &str, session: &str) -> Client {
        let env = ActorEnv {
            session: Some(session.into()),
            ..ActorEnv::default()
        };
        let mut c = Client::start(self.backend(env), Default::default());
        c.initialize(client_name).await;
        c
    }
}
