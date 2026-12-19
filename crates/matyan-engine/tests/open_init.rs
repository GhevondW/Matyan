//! Open and init in `dir:` and `branch:` mode (runtime.md sections 2, 3, 12 and 13).

mod common;

use std::path::Path;
use std::process::Command;

use common::{Fixture, copy_dir, empty_gitconfig, env_for, git};
use matyan_engine::*;

fn init_in(dir: &Path, home: &Path, data: Option<&str>) -> Result<(Engine, InitReport)> {
    let opts = OpenOptions::with_env(dir, env_for(home, "laptop", "alice"));
    Engine::init(
        InitOptions {
            project: None,
            prefix: None,
            data: data.map(str::to_string),
            dir: None,
        },
        opts,
    )
}

fn open_in(dir: &Path, home: &Path) -> Result<Engine> {
    Engine::open(OpenOptions::with_env(dir, env_for(home, "laptop", "alice")))
}

#[test]
fn dir_mode_init_and_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let base = matyan_store::fsutil::canonicalize(tmp.path()).unwrap();
    let home = base.join("home");
    let proj = base.join("My Project");
    std::fs::create_dir_all(proj.join("sub/deeper")).unwrap();

    // Outside git, --data is required.
    let err = init_in(&proj, &home, None).unwrap_err();
    assert_eq!(err.code, ErrorCode::Arg);
    // Nothing to open yet.
    assert_eq!(
        open_in(&proj, &home).unwrap_err().code,
        ErrorCode::NoProject
    );

    let (mut e, r) = init_in(&proj, &home, Some("dir:data")).unwrap();
    assert_eq!(r.project, "my-project");
    assert_eq!(r.prefix, "my");
    assert!(!r.adopted);
    let manifest = std::fs::read_to_string(proj.join(".matyan.toml")).unwrap();
    assert_eq!(
        manifest,
        "matyan = 1\nproject = \"my-project\"\nprefix = \"my\"\ndata = \"dir:data\"\n"
    );
    assert_eq!(
        std::fs::read_to_string(proj.join(".matyan/.gitignore")).unwrap(),
        "*\n"
    );
    assert_eq!(
        std::fs::read_to_string(proj.join("data/.gitattributes")).unwrap(),
        "* -text\n"
    );
    assert!(proj.join("data/ops").is_dir());
    assert!(e.is_trusted());
    let id = e
        .create(&CreateRequest {
            title: "Persisted".into(),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    assert!(id.starts_with("my-"));
    drop(e);

    // Reopen from a subdirectory: same project, same state.
    let mut e = open_in(&proj.join("sub/deeper"), &home).unwrap();
    assert_eq!(e.ticket(&id).unwrap().ticket.title, "Persisted");
    assert_eq!(e.locations().state_dir, proj.join(".matyan/state"));
    assert!(e.replica_id().is_some());
    // Init again: E_EXISTS.
    assert_eq!(
        init_in(&proj, &home, Some("dir:data")).unwrap_err().code,
        ErrorCode::Exists
    );
    // MATYAN_MANIFEST overrides discovery.
    let mut env = env_for(&home, "laptop", "alice");
    env.matyan_manifest = Some(proj.join(".matyan.toml"));
    let e2 = Engine::open(OpenOptions::with_env(&base, env)).unwrap();
    assert_eq!(e2.project(), "my-project");
}

#[test]
fn a_copied_project_starts_untrusted_and_gets_a_new_replica() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    e.create(&CreateRequest {
        title: "Original".into(),
        ..Default::default()
    })
    .unwrap();
    let old_replica = e.replica_id().unwrap().clone();
    drop(e);
    let copy = f.tmp.path().join("copy");
    copy_dir(&f.root, &copy);
    let mut e = open_in(&copy, &f.home).unwrap();
    assert!(!e.is_trusted(), "a copy is a new location");
    assert_eq!(e.list(&ListFilter::default()).unwrap().total, 1);
    e.trust().unwrap();
    e.create(&CreateRequest {
        title: "In the copy".into(),
        ..Default::default()
    })
    .unwrap();
    assert_ne!(e.replica_id().unwrap(), &old_replica);
    assert!(e.take_warnings().iter().any(|w| w.kind == "replica"));
}

#[test]
fn branch_mode_init_keeps_the_code_repo_clean() {
    let f = Fixture::branch_mode();
    let mut e = f.human();
    let g = matyan_store::fsutil::canonicalize(&f.root.join(".git")).unwrap();
    assert_eq!(e.locations().data_dir, g.join("matyan/data"));
    assert_eq!(e.locations().state_dir, g.join("matyan/state"));
    assert!(e.has_git());
    assert_eq!(e.data_branch(), Some("matyan-data"));
    let id = e
        .create(&CreateRequest {
            title: "On the branch".into(),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    // The change file is pending in the data dir; the branch holds only the init commit.
    let files = matyan_store::changes::list_ops(&g.join("matyan/data")).unwrap();
    assert_eq!(files.files.len(), 1);
    let log = git(&f.root, &["log", "--format=%s", "matyan-data"]);
    assert_eq!(log.trim(), "matyan: init project demo");
    let tree = git(&f.root, &["ls-tree", "-r", "--name-only", "matyan-data"]);
    assert_eq!(tree.trim(), ".gitattributes");
    // The code repo sees only the new manifest.
    let status = git(&f.root, &["status", "--porcelain"]);
    assert_eq!(status.trim(), "?? .matyan.toml");
    // HEAD is still the unborn main branch.
    let head = git(&f.root, &["symbolic-ref", "HEAD"]);
    assert_eq!(head.trim(), "refs/heads/main");
    let _ = id;
    // doctor is happy.
    let r = e.doctor(DoctorOptions::default()).unwrap();
    assert_eq!(r.exit_code(), 0, "{:#?}", r.checks);
}

#[test]
fn branch_mode_worktrees_share_one_state() {
    let f = Fixture::branch_mode();
    git(&f.root, &["add", ".matyan.toml"]);
    git(&f.root, &["commit", "-qm", "Connect to Matyan"]);
    let wt = f.tmp.path().join("wt");
    git(
        &f.root,
        &[
            "worktree",
            "add",
            "-q",
            wt.to_str().unwrap(),
            "-b",
            "feature",
        ],
    );
    let mut main = f.human();
    let id = main
        .create(&CreateRequest {
            title: "Seen from the worktree".into(),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    let mut other = open_in(&wt, &f.home).unwrap();
    assert_eq!(other.locations().state_dir, main.locations().state_dir);
    assert_eq!(other.locations().data_dir, main.locations().data_dir);
    // Trust is per data location, so the worktree shares it.
    assert!(other.is_trusted());
    assert_eq!(
        other.ticket(&id).unwrap().ticket.title,
        "Seen from the worktree"
    );
    // Views are per worktree.
    assert_ne!(other.views_dir(), main.views_dir());
    assert!(other.views_dir().join(format!("{id}.md")).exists());
}

/// Commits the data dir's pending op files to the data branch with plumbing, as a sync would.
fn commit_data(repo: &Path) {
    let g = repo.join(".git");
    let data = g.join("matyan/data");
    let idx = g.join("matyan/state/test.index");
    let run = |args: &[&str]| -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(repo)
            .env("GIT_INDEX_FILE", &idx)
            .env("GIT_DIR", &g)
            .env("GIT_WORK_TREE", &data)
            .env("GIT_CONFIG_GLOBAL", empty_gitconfig())
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{:?}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    run(&["read-tree", "matyan-data"]);
    run(&["add", "-f", "ops"]);
    let tree = run(&["write-tree"]);
    let parent = run(&["rev-parse", "matyan-data"]);
    let commit = run(&[
        "commit-tree",
        &tree,
        "-p",
        &parent,
        "-m",
        "matyan: test commit",
    ]);
    run(&["update-ref", "refs/heads/matyan-data", &commit]);
    std::fs::write(g.join("matyan/state/materialized"), format!("{commit}\n")).unwrap();
}

#[test]
fn a_fresh_clone_materializes_the_data_branch_from_origin() {
    let f = Fixture::branch_mode();
    let mut e = f.human();
    let id = e
        .create(&CreateRequest {
            title: "Travels by git".into(),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    drop(e);
    commit_data(&f.root);
    git(&f.root, &["add", ".matyan.toml"]);
    git(&f.root, &["commit", "-qm", "Connect to Matyan"]);
    let clone = f.tmp.path().join("clone");
    git(
        f.tmp.path(),
        &[
            "clone",
            "-q",
            f.root.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    // The clone has origin/matyan-data but no local branch and no materialized data.
    let mut c = open_in(&clone, &f.home).unwrap();
    assert!(!c.is_trusted(), "a fresh clone starts untrusted");
    let t = c.ticket(&id).unwrap();
    assert_eq!(t.ticket.title, "Travels by git");
    let branches = git(&clone, &["branch", "--list", "matyan-data"]);
    assert!(branches.contains("matyan-data"));
    // Reads work; writes need trust.
    let err = c.comment(&id, "hello", None).unwrap_err();
    assert_eq!(err.code, ErrorCode::Untrusted);
    c.trust().unwrap();
    c.comment(&id, "hello from the clone", None).unwrap();
    // A clone without the remote branch gets an empty root and a warning.
    let lonely = f.tmp.path().join("lonely");
    git(
        f.tmp.path(),
        &[
            "clone",
            "-q",
            "--single-branch",
            "-b",
            "main",
            f.root.to_str().unwrap(),
            lonely.to_str().unwrap(),
        ],
    );
    let mut l = open_in(&lonely, &f.home).unwrap();
    assert_eq!(l.list(&ListFilter::default()).unwrap().total, 0);
    let _ = l.take_warnings();
}

#[test]
fn branch_mode_needs_a_git_repo() {
    let tmp = tempfile::tempdir().unwrap();
    let base = matyan_store::fsutil::canonicalize(tmp.path()).unwrap();
    let home = base.join("home");
    let proj = base.join("nogit");
    std::fs::create_dir_all(&proj).unwrap();
    let err = init_in(&proj, &home, Some("branch:matyan-data")).unwrap_err();
    assert_eq!(err.code, ErrorCode::Arg);
    assert!(err.message.contains("git"), "{}", err.message);
    // Inside a git work tree, branch mode is the default.
    git(&proj, &["init", "-q"]);
    let (e, r) = init_in(&proj, &home, None).unwrap();
    assert_eq!(r.data, "branch:matyan-data");
    assert_eq!(r.data_note, "new, empty");
    assert!(e.has_git());
}
