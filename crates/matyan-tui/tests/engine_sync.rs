//! The sync key on a real branch-mode project with a local bare remote: the job runs the
//! engine's sync on its own engine, reports its steps, and the status bar then shows the
//! fetch state. A second machine receives what the first pushed. The first machine's remote is
//! a relative URL (`../code.git`), resolved as the user's git resolves it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use matyan_engine::{Engine, InitOptions, OpenOptions, SyncOptions};
use matyan_store::Env;
use matyan_tui::model::SyncStatus;
use matyan_tui::{App, EngineBackend, OptionsFn, UiBackend, render_ascii};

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

    fn env(&self, machine: &str) -> Env {
        Env {
            matyan_home: Some(self.root.join(format!("home-{machine}"))),
            matyan_machine: Some(machine.into()),
            matyan_human: Some(format!("{machine}-human")),
            ..Env::default()
        }
    }

    fn options(&self, machine: &str, code: &Path) -> OpenOptions {
        let mut o = OpenOptions::with_env(code, self.env(machine));
        o.git_env = self.git_env.clone();
        o.views = false;
        o
    }

    fn options_fn(&self, machine: &str, code: &Path) -> OptionsFn {
        let (code, env, git_env) = (code.to_path_buf(), self.env(machine), self.git_env.clone());
        Arc::new(move || {
            let mut o = OpenOptions::with_env(&code, env.clone());
            o.git_env = git_env.clone();
            o.views = false;
            o
        })
    }
}

#[test]
fn the_sync_key_runs_the_engines_sync_and_the_status_bar_shows_the_fetch() {
    let w = World::new();
    w.git(&w.root, &["init", "-q", "--bare", "code.git"]);
    // Machine a: a code repo whose origin is a relative URL, a branch-mode project.
    let a = w.root.join("a");
    w.git(&w.root, &["init", "-q", "a"]);
    std::fs::write(a.join("README.md"), "code\n").unwrap();
    w.git(&a, &["add", "README.md"]);
    w.git(&a, &["commit", "-q", "-m", "code"]);
    w.git(&a, &["remote", "add", "origin", "../code.git"]);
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

    let mut app = App::new(
        EngineBackend::open(w.options_fn("a", &a)).unwrap(),
        matyan_tui::now_ms(),
    );
    let created = app
        .backend_mut()
        .create(matyan_tui::NewTicket {
            title: "Pushed from the TUI".into(),
            ..Default::default()
        })
        .unwrap();
    let id = created.ticket.unwrap();
    let s = app.backend_mut().snapshot().unwrap().status;
    assert_eq!(s.pending, 1);
    assert_eq!((s.ahead, s.behind, s.last_fetch_ms), (None, None, None));
    assert_eq!(s.remote.as_deref(), Some("origin"));

    // `s`: the job runs on a thread of its own, as the TUI's loop runs it.
    common_press_s(&mut app);
    let job = app.take_sync_job().expect("a sync job");
    let steps = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = Arc::clone(&steps);
    let r = std::thread::spawn(move || {
        job.run(&move |step: &str| seen.lock().unwrap().push(step.to_string()))
    })
    .join()
    .unwrap()
    .expect("the sync");
    assert_eq!(r.status, SyncStatus::Ok, "{r:?}");
    assert_eq!((r.committed, r.pushed), (1, 1), "{r:?}");
    assert_eq!(*steps.lock().unwrap(), ["commit", "fetch", "push"]);
    app.sync_finished(Ok(r));
    let screen = render_ascii(&app, 100, 24).join("\n");
    assert!(screen.contains("committed 1 change; pushed"), "{screen}");
    let s = app.backend_mut().snapshot().unwrap().status;
    assert_eq!(s.pending, 0);
    assert_eq!((s.ahead, s.behind), (Some(0), Some(0)));
    assert!(s.last_fetch_ms.is_some());
    let screen = render_ascii(&app, 100, 24).join("\n");
    assert!(
        screen.contains("pending 0 | ahead 0, behind 0 | last fetch "),
        "{screen}"
    );

    // Machine b clones the code repo (which brings the data branch along), trusts the project
    // and has the ticket; its sync is up to date.
    w.git(
        &w.root,
        &[
            "clone",
            "-q",
            w.root.join("code.git").to_str().unwrap(),
            "b",
        ],
    );
    let b = w.root.join("b");
    let mut eb = Engine::open(w.options("b", &b)).unwrap();
    eb.trust().unwrap();
    let rb = eb.sync(&SyncOptions::default()).unwrap();
    assert_eq!(rb.status, matyan_engine::SyncStatus::Ok, "{rb:?}");
    assert_eq!(eb.ticket(&id).unwrap().ticket.title, "Pushed from the TUI");
}

/// `s` on the board.
fn common_press_s(app: &mut App<EngineBackend>) {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
}
