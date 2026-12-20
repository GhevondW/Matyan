//! The `sync` tool on two machines that share a branch-mode project through a local bare
//! remote: the response text of mcp.md section 5.12, the `sync_stale` state notice (in its "no
//! fetch yet" form) once per session, and new conflicts shown in the body and so not notified
//! again.

mod common;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::client::Client;
use matyan_engine::{ActorEnv, Engine, InitOptions, OpenOptions};
use matyan_mcp::EngineBackend;
use matyan_store::Env;
use serde_json::json;

struct World {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    git_env: Vec<(OsString, OsString)>,
}

impl World {
    fn new() -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = matyan_store::fsutil::canonicalize(tmp.path()).unwrap();
        let home = root.join("userhome");
        std::fs::create_dir_all(&home).unwrap();
        let gitconfig = root.join("gitconfig");
        std::fs::write(&gitconfig, "[init]\n\tdefaultBranch = main\n").unwrap();
        let git_env: Vec<(OsString, OsString)> = vec![
            ("HOME".into(), home.clone().into()),
            ("XDG_CONFIG_HOME".into(), home.join(".config").into()),
            ("GIT_CONFIG_GLOBAL".into(), gitconfig.into()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            ("GIT_AUTHOR_NAME".into(), "Test".into()),
            ("GIT_AUTHOR_EMAIL".into(), "test@example.invalid".into()),
            ("GIT_COMMITTER_NAME".into(), "Test".into()),
            ("GIT_COMMITTER_EMAIL".into(), "test@example.invalid".into()),
        ];
        World {
            _tmp: tmp,
            root,
            git_env,
        }
    }

    fn git(&self, dir: &Path, args: &[&str]) {
        let mut c = Command::new("git");
        c.args(args).current_dir(dir);
        for v in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
            c.env_remove(v);
        }
        for (k, v) in &self.git_env {
            c.env(k, v);
        }
        let out = c.output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn options(&self, machine: &str, code: &Path) -> OpenOptions {
        let mut o = OpenOptions::with_env(
            code,
            Env {
                matyan_home: Some(self.root.join(format!("home-{machine}"))),
                matyan_machine: Some(machine.into()),
                matyan_human: Some(format!("{machine}-human")),
                ..Env::default()
            },
        );
        o.git_env = self.git_env.clone();
        o.views = false;
        o
    }

    /// An initialized MCP client of the agent `claude-code#<session>` on `machine`.
    async fn client(&self, machine: &str, code: &Path, session: &str) -> Client {
        let o = self.options(machine, code);
        let (dir, env, git_env) = (code.to_path_buf(), o.env.clone(), o.git_env.clone());
        let backend = EngineBackend::new(
            Box::new(move || {
                let mut o = OpenOptions::with_env(&dir, env.clone());
                o.git_env = git_env.clone();
                o.views = false;
                Ok(o)
            }),
            ActorEnv {
                session: Some(session.into()),
                ..ActorEnv::default()
            },
        );
        let mut c = Client::start(backend, Default::default());
        c.initialize("claude-code").await;
        c
    }
}

/// The text after the notices.
fn body(text: &str) -> String {
    text.lines()
        .skip_while(|l| l.starts_with("! "))
        .collect::<Vec<_>>()
        .join("\n")
}

fn id_of(created: &str) -> String {
    body(created)
        .strip_prefix("created ")
        .unwrap()
        .split(' ')
        .next()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn two_machines_sync_through_a_bare_remote() {
    let w = World::new();
    w.git(&w.root, &["init", "-q", "--bare", "code.git"]);
    let a = w.root.join("a");
    w.git(&w.root, &["init", "-q", "a"]);
    std::fs::write(a.join("README.md"), "code\n").unwrap();
    w.git(&a, &["add", "README.md"]);
    w.git(&a, &["commit", "-q", "-m", "code"]);
    let remote = w.root.join("code.git");
    w.git(&a, &["remote", "add", "origin", remote.to_str().unwrap()]);
    Engine::init(
        InitOptions {
            project: Some("demo".into()),
            prefix: Some("mt".into()),
            data: Some("branch:matyan-data".into()),
            dir: Some(a.clone()),
        },
        w.options("a", &a),
    )
    .expect("init");
    w.git(&a, &["add", ".matyan.toml"]);
    w.git(&a, &["commit", "-q", "-m", "Connect to Matyan"]);
    w.git(&a, &["push", "-q", "origin", "main"]);
    // Machine b clones before any data was pushed, and trusts the project.
    w.git(&w.root, &["clone", "-q", remote.to_str().unwrap(), "b"]);
    let b = w.root.join("b");
    Engine::open(w.options("b", &b)).unwrap().trust().unwrap();

    let mut ca = w.client("a", &a, "s1").await;
    // The first response says that nothing was fetched yet; once per session.
    let (text, err) = ca
        .call("create", json!({"title": "Shared work", "priority": 2}))
        .await;
    assert!(!err, "{text}");
    assert_eq!(
        text.lines().next().unwrap(),
        "! sync_stale: no fetch yet; 0 local changes not pushed. Call sync when convenient."
    );
    let id = id_of(&text);
    let (text, _) = ca.call("next", json!({})).await;
    assert!(!text.contains("! sync_stale"), "{text}");

    let (text, err) = ca.call("sync", json!({})).await;
    assert!(!err, "{text}");
    assert_eq!(text, "synced: committed 1 change, pushed");
    let (text, _) = ca.call("sync", json!({})).await;
    assert_eq!(text, "synced: nothing to commit; up to date");

    let mut cb = w.client("b", &b, "s2").await;
    let (text, err) = cb.call("sync", json!({"push": false})).await;
    assert!(!err, "{text}");
    assert_eq!(
        body(&text),
        "synced: received 1 change on 1 ticket; not pushed (push: false)"
    );
    let (text, _) = cb.call("get", json!({"id": id})).await;
    assert!(
        body(&text).starts_with(&format!("{id} todo p2 Shared work")),
        "{text}"
    );

    // Concurrent priorities on both machines: b's sync brings the conflict and shows it.
    let (text, err) = ca.call("update", json!({"id": id, "priority": 3})).await;
    assert!(!err, "{text}");
    let (text, err) = cb.call("update", json!({"id": id, "priority": 1})).await;
    assert!(!err, "{text}");
    let (text, err) = ca.call("sync", json!({})).await;
    assert!(!err, "{text}");
    let (text, err) = cb.call("sync", json!({})).await;
    assert!(!err, "{text}");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0], "synced: committed 1 change, pushed; received 1 change on 1 ticket",
        "{text}"
    );
    assert_eq!(lines[1], "new conflicts 1:");
    assert!(
        lines[2].contains(&format!(" field {id} priority: a")) && lines[2].ends_with("=> b"),
        "{text}"
    );
    let cf = lines[2].split(' ').next().unwrap().to_string();
    // Shown in the body, so b gets no conflict notice for it.
    let (text, _) = cb.call("next", json!({})).await;
    assert!(!text.contains("! conflict"), "{text}");
    // a wrote to the ticket too: its next sync shows the conflict once, as a notice or in the
    // body.
    let (text, err) = ca.call("sync", json!({})).await;
    assert!(!err, "{text}");
    let (more, _) = ca.call("next", json!({})).await;
    assert_eq!(
        text.matches(&cf).count() + more.matches(&cf).count(),
        1,
        "{text}\n---\n{more}"
    );

    // With `sync_before_claim`, a claim syncs around itself and says so (mcp.md 3.5).
    Engine::open(w.options("a", &a))
        .unwrap()
        .config_set("sync_before_claim", json!(true))
        .unwrap();
    let (text, err) = ca.call("claim", json!({"id": id})).await;
    assert!(!err, "{text}");
    let claimed = body(&text);
    let lines: Vec<&str> = claimed.lines().collect();
    assert!(
        lines[0].starts_with(&format!(
            "claimed {id} (status todo->in_progress, lease 30m)"
        )),
        "{text}"
    );
    assert_eq!(lines[1], "sync: received 0 changes; claim pushed", "{text}");
    ca.close().await.unwrap();
    cb.close().await.unwrap();
}
