//! Shared harness for the agent-workflow tests: "machines" (a project directory and a Matyan
//! home each) that run the `matyan` binary as the human or as an agent session, a "sync" that
//! copies change files between two dir-mode projects, and change files written by hand for
//! states that need the past (expired leases).
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use matyan_core::validate::encode_valid;
use matyan_core::{Actor, ActorKind, Change, Hlc, Op, ReplicaId};
use serde_json::Value;

pub const BIN: &str = env!("CARGO_BIN_EXE_matyan");

pub struct Out {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Out {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.stdout)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {}\n{}", self.stdout, self.stderr))
    }
}

/// An empty git config file, for `GIT_CONFIG_GLOBAL` (portable, unlike `/dev/null`).
pub fn empty_gitconfig() -> PathBuf {
    let p = std::env::temp_dir().join(format!("matyan-cli-flow-gitconfig-{}", std::process::id()));
    if !p.exists() {
        std::fs::write(&p, "").unwrap();
    }
    p
}

/// A portable `cp -R` that skips the names in `skip` at the top level.
pub fn copy_dir(from: &Path, to: &Path, skip: &[&str]) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if skip.iter().any(|s| name == *s) {
            continue;
        }
        let target = to.join(&name);
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target, &[]);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

pub fn output(mut c: Command) -> Out {
    let o = c.output().expect("matyan runs");
    Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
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
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

/// One machine: a Matyan home, a project directory, a machine name and a human.
pub struct Machine {
    pub home: PathBuf,
    pub dir: PathBuf,
    pub machine: String,
    pub human: String,
}

impl Machine {
    pub fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .current_dir(&self.dir)
            .env("MATYAN_HOME", &self.home)
            .env("MATYAN_MACHINE", &self.machine)
            .env("MATYAN_HUMAN", &self.human)
            .env("GIT_CONFIG_GLOBAL", empty_gitconfig())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .env_remove("CLAUDECODE")
            .env_remove("MATYAN_AGENT")
            .env_remove("MATYAN_SESSION")
            .env_remove("MATYAN_MODEL")
            .env_remove("MATYAN_MANIFEST")
            .env_remove("CLAUDE_ENV_FILE")
            .env_remove("NO_COLOR")
            .env_remove("VISUAL")
            .env_remove("EDITOR")
            .stdin(Stdio::null());
        c
    }

    /// As the human.
    pub fn run(&self, args: &[&str]) -> Out {
        output(self.cmd(args))
    }

    pub fn ok(&self, args: &[&str]) -> Out {
        let o = self.run(args);
        assert_eq!(
            o.code, 0,
            "{} matyan {args:?}:\n{}\n{}",
            self.machine, o.stdout, o.stderr
        );
        o
    }

    pub fn json(&self, args: &[&str]) -> Value {
        let mut a = args.to_vec();
        a.push("--json");
        let o = self.run(&a);
        let v = o.json();
        assert_eq!(v["ok"], true, "matyan {args:?}: {}", o.stdout);
        v
    }

    /// As the agent `name`, session `session` (compact output by default).
    pub fn agent_cmd(&self, name: &str, session: &str, args: &[&str]) -> Command {
        let mut c = self.cmd(args);
        c.env("MATYAN_AGENT", name).env("MATYAN_SESSION", session);
        c
    }

    pub fn agent(&self, name: &str, session: &str, args: &[&str]) -> Out {
        output(self.agent_cmd(name, session, args))
    }

    pub fn agent_ok(&self, name: &str, session: &str, args: &[&str]) -> Out {
        let o = self.agent(name, session, args);
        assert_eq!(
            o.code, 0,
            "{name}#{session} matyan {args:?}:\n{}\n{}",
            o.stdout, o.stderr
        );
        o
    }

    pub fn agent_json(&self, name: &str, session: &str, args: &[&str]) -> Value {
        let mut a = args.to_vec();
        a.push("--json");
        self.agent(name, session, &a).json()
    }

    /// Creates a ticket as the human; returns its ID.
    pub fn create(&self, title: &str, extra: &[&str]) -> String {
        let mut a = vec!["create", title, "-q"];
        a.extend_from_slice(extra);
        self.ok(&a).stdout.trim().to_string()
    }

    /// The data dir of a `dir:.matyan-data` project (where `ops/` is).
    pub fn data_dir(&self) -> PathBuf {
        self.dir.join(".matyan-data")
    }

    /// The number of change files.
    pub fn change_count(&self) -> usize {
        fn count(p: &Path) -> usize {
            std::fs::read_dir(p)
                .map(|d| {
                    d.filter_map(|e| e.ok())
                        .map(|e| {
                            if e.file_type().unwrap().is_dir() {
                                count(&e.path())
                            } else {
                                usize::from(e.file_name().to_string_lossy().ends_with(".json"))
                            }
                        })
                        .sum()
                })
                .unwrap_or(0)
        }
        count(&self.data_dir().join("ops"))
    }

    /// Writes a change by `actor` from replica `replica` into the data dir, as a sync would.
    pub fn drop_change(&self, replica: &str, actor: Actor, hlc: Hlc, ops: Vec<Op>) -> String {
        let change = Change {
            v: 1,
            hlc,
            replica: ReplicaId::parse(replica).unwrap(),
            actor,
            seen: BTreeMap::new(),
            ops,
            extra: BTreeMap::new(),
        };
        let (rel, bytes, record) = encode_valid(&change).unwrap();
        let path = self.data_dir().join(&rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        record.id.to_string()
    }
}

/// An agent actor `laptop/<name>#<session>` as change files spell it.
pub fn agent_actor(machine: &str, name: &str, session: &str) -> Actor {
    Actor {
        kind: ActorKind::Agent,
        name: name.into(),
        machine: machine.into(),
        model: None,
        session: Some(session.into()),
        extra: BTreeMap::new(),
    }
}

/// A temp world with machines in it.
pub struct World {
    _tmp: tempfile::TempDir,
    pub base: PathBuf,
}

impl World {
    pub fn new() -> World {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        World { _tmp: tmp, base }
    }

    /// A machine whose project directory is `<base>/<machine>/proj` (not initialized).
    pub fn machine(&self, machine: &str, human: &str) -> Machine {
        let root = self.base.join(machine);
        let dir = root.join("proj");
        std::fs::create_dir_all(&dir).unwrap();
        Machine {
            home: root.join("home"),
            dir,
            machine: machine.into(),
            human: human.into(),
        }
    }

    /// The first machine, `laptop` with the human `alice`, with a dir-mode project `demo`
    /// (prefix `mt`).
    pub fn laptop(&self) -> Machine {
        let m = self.machine("laptop", "alice");
        m.ok(&[
            "init",
            "--data",
            "dir:.matyan-data",
            "--prefix",
            "mt",
            "--project",
            "demo",
        ]);
        m
    }

    /// A second machine, `desk` with the human `bob`, with a copy of `from`'s project (its
    /// local state left out), trusted.
    pub fn second(&self, from: &Machine) -> Machine {
        let m = self.machine("desk", "bob");
        copy_dir(&from.dir, &m.dir, &[".matyan"]);
        m.ok(&["trust", "--yes"]);
        m
    }
}

/// Copies every change file of `from` into `to`, as a sync would (both ways: call twice).
pub fn sync_into(from: &Machine, to: &Machine) {
    copy_dir(
        &from.data_dir().join("ops"),
        &to.data_dir().join("ops"),
        &[],
    );
}

/// Both ways.
pub fn sync(a: &Machine, b: &Machine) {
    sync_into(a, b);
    sync_into(b, a);
}

/// The ID of the first conflict of `kind` in `matyan conflicts --json` on `m`.
pub fn conflict_of(m: &Machine, kind: &str) -> Value {
    let v = m.json(&["conflicts"]);
    v["conflicts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["kind"] == kind)
        .unwrap_or_else(|| panic!("no {kind} conflict: {v}"))
        .clone()
}

/// The current wall time in ms.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}
