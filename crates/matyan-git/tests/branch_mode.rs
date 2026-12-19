//! Branch mode: the data branch inside a code repo, created and synced with plumbing only
//! (runtime.md sections 9.1, 12). The user's HEAD, index, worktrees, config and hooks stay
//! untouched.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use common::*;
use matyan_git::{ATTRIBUTES_CONTENT, BranchSource, GitError, ObjectFormat, PushKind, Repo, mode};

/// Hooks that would reveal Matyan running user code. `reference-transaction` runs even for
/// plumbing `update-ref` unless `core.hooksPath` is overridden.
const HOOKS: &[&str] = &[
    "reference-transaction",
    "pre-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "post-checkout",
    "post-merge",
    "post-rewrite",
    "post-index-change",
    "pre-push",
    "pre-auto-gc",
];

/// Bytes of the user's repo state that Matyan must never change.
#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    git_files: BTreeMap<String, Option<Vec<u8>>>,
    main_worktree: BTreeMap<String, Vec<u8>>,
    linked_worktree: BTreeMap<String, Vec<u8>>,
    user_refs: String,
    status: String,
}

fn snapshot(env: &TestEnv, code: &Path, wt: &Path) -> Snapshot {
    let g = code.join(".git");
    let names = [
        "HEAD",
        "index",
        "config",
        "FETCH_HEAD",
        "ORIG_HEAD",
        "MERGE_HEAD",
        "logs/HEAD",
        "refs/heads/main",
        "worktrees/code-wt/HEAD",
        "worktrees/code-wt/index",
        "worktrees/code-wt/logs/HEAD",
    ];
    let git_files = names
        .iter()
        .map(|n| (n.to_string(), std::fs::read(g.join(n)).ok()))
        .collect();
    let user_refs = env.ok(
        code,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/heads/main",
            "refs/heads/feat",
            "refs/remotes/origin/main",
        ],
    );
    // --no-optional-locks: `status` must not refresh (rewrite) the index it is checking.
    let status = env.ok(code, &["--no-optional-locks", "status", "--porcelain=v1"])
        + &env.ok(wt, &["--no-optional-locks", "status", "--porcelain=v1"]);
    Snapshot {
        git_files,
        main_worktree: read_tree(code, &[".git"]),
        linked_worktree: read_tree(wt, &[]),
        user_refs,
        status,
    }
}

fn leaves_user_state_untouched(format: ObjectFormat) {
    let env = TestEnv::new(format);
    // A hostile user config: without Matyan's overrides this rewrites line endings.
    env.set_global("core.autocrlf", "true");
    let remote = env.bare_remote("remote.git");
    let code = env.code_repo("code", Some(&remote));
    // The user's work in progress: staged, unstaged, untracked, and a linked worktree with
    // its own staged change.
    std::fs::write(code.join("staged.txt"), "staged\n").unwrap();
    env.ok(&code, &["add", "staged.txt"]);
    std::fs::write(code.join("README.md"), "hello, edited\n").unwrap();
    std::fs::write(code.join("untracked.txt"), "u\n").unwrap();
    let wt = env.path("code-wt");
    env.ok(&code, &["worktree", "add", "-q", &s(&wt), "-b", "feat"]);
    std::fs::write(wt.join("wt-staged.txt"), "w\n").unwrap();
    env.ok(&wt, &["add", "wt-staged.txt"]);

    let log = env.path("hooklog");
    for h in HOOKS {
        env.hook(
            &code.join(".git"),
            h,
            &format!("echo {h} >> \"{}\"", sh_path(&log)),
        );
    }
    // Control: the hooks really run for the user's own plumbing.
    env.ok(&code, &["update-ref", "refs/heads/control", "HEAD"]);
    let ran = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        ran.contains("reference-transaction"),
        "control hook: {ran:?}"
    );
    env.ok(&code, &["update-ref", "-d", "refs/heads/control"]);
    std::fs::remove_file(&log).unwrap();

    let before = snapshot(&env, &code, &wt);

    // Matyan, started from the linked worktree.
    let a = Machine::branch_mode(&env, &wt, "a");
    assert_eq!(a.repo.git_dir(), code.join(".git"));
    assert_eq!(source(&a), BranchSource::Created);
    a.write_change("", "one");
    a.write_change("", "two");
    let rep = a.sync().unwrap();
    assert_eq!(rep.committed, 2);
    assert_eq!(rep.push, Some(PushKind::Created));
    assert_eq!(rep.pushed, 2);

    // A second machine pushes; the first one then has to union-merge.
    let code_b = env.clone(&remote, "code-b", &[]);
    let b = Machine::branch_mode(&env, &code_b, "b");
    assert_eq!(source(&b), BranchSource::FromRemote);
    b.write_change("", "three");
    b.sync().unwrap();
    a.write_change("", "four");
    let rep = a.sync().unwrap();
    assert_eq!(rep.merge.as_deref(), Some("merged"));
    assert_eq!(rep.push, Some(PushKind::FastForward));
    b.sync().unwrap();
    assert_converged(&a, &b);

    let after = snapshot(&env, &code, &wt);
    assert_eq!(before, after, "the user's repo state changed");
    assert!(
        !log.exists(),
        "hooks ran: {}",
        std::fs::read_to_string(&log).unwrap_or_default()
    );

    // Bytes are exact despite core.autocrlf=true, and the root holds `* -text`.
    let tip = a.tip().unwrap();
    for e in a.repo.list_tree(&tip).unwrap() {
        assert_eq!(e.mode, mode::REGULAR);
        let blob = a.repo.read_blob(&e.id).unwrap();
        assert!(!blob.contains(&b'\r'), "CR in {}", e.path);
        if e.path == ".gitattributes" {
            assert_eq!(blob, ATTRIBUTES_CONTENT);
        } else {
            assert_eq!(blob, std::fs::read(a.file(&e.path)).unwrap());
        }
    }
    assert!(a.tree_paths().contains(".gitattributes"));
}

fn fresh_clone_takes_the_remote_branch(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let remote = env.bare_remote("remote.git");
    let code = env.code_repo("code", Some(&remote));
    let a = Machine::branch_mode(&env, &code, "a");
    a.write_change("", "a1");
    a.write_change("", "a2");
    a.sync().unwrap();

    let fresh = env.clone(&remote, "fresh", &[]);
    let f = Machine::branch_mode(&env, &fresh, "f");
    assert_eq!(source(&f), BranchSource::FromRemote);
    assert_eq!(f.tip(), a.tip());
    assert_converged(&a, &f);
    let rep = f.sync().unwrap();
    assert_eq!(rep.push, None, "nothing to push");
    assert_eq!(rep.merge.as_deref(), Some("up-to-date"));

    // Opening again finds the branch.
    let again = Machine::branch_mode(&env, &fresh, "f");
    assert_eq!(source(&again), BranchSource::Existing);
    assert_eq!(env.ok(&fresh, &["symbolic-ref", "HEAD"]), "refs/heads/main");
}

fn single_branch_clone_merges_unrelated_histories(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let remote = env.bare_remote("remote.git");
    let code = env.code_repo("code", Some(&remote));
    let a = Machine::branch_mode(&env, &code, "a");
    a.write_change("", "a1");
    a.sync().unwrap();

    let single = env.clone(&remote, "single", &["--single-branch", "-b", "main"]);
    let m = Machine::branch_mode(&env, &single, "s");
    assert_eq!(source(&m), BranchSource::Created, "no origin/matyan-data");
    m.write_change("", "s1");
    let rep = m.sync().unwrap();
    assert_eq!(rep.merge.as_deref(), Some("merged"));
    assert_eq!(rep.received.len(), 1);
    assert_eq!(rep.push, Some(PushKind::FastForward));
    let rep = a.sync().unwrap();
    assert_eq!(rep.merge.as_deref(), Some("fast-forward"));
    assert_converged(&a, &m);
    assert_eq!(a.data_files().len(), 2);
}

fn discovery_helpers(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let remote = env.bare_remote("remote.git");
    let code = env.code_repo("code", Some(&remote));
    let wt = env.path("code-wt");
    env.ok(&code, &["worktree", "add", "-q", &s(&wt), "-b", "feat"]);
    let g = code.join(".git");
    let inside = g.join("matyan").join("data");
    std::fs::create_dir_all(&inside).unwrap();
    for dir in [&code, &wt, &g, &inside] {
        assert_eq!(
            env.git.common_dir(dir).unwrap(),
            g,
            "from {}",
            dir.display()
        );
    }
    let outside = env.path("not-a-repo");
    std::fs::create_dir_all(&outside).unwrap();
    assert!(matches!(
        env.git.common_dir(&outside),
        Err(GitError::NotARepository { .. })
    ));
    assert_eq!(env.git.show_toplevel(&code).unwrap(), Some(code.clone()));
    assert_eq!(env.git.show_toplevel(&wt).unwrap(), Some(wt.clone()));
    assert_eq!(env.git.show_toplevel(&g).unwrap(), None);

    let state = g.join("matyan").join("state");
    let repo = Repo::open(&env.git, &g, env.opts(&state, "m")).unwrap();
    assert_eq!(repo.object_format(), format);
    assert!(!repo.is_bare().unwrap());
    assert_eq!(repo.head_branch().unwrap().as_deref(), Some("main"));
    let choice = repo.choose_remote(BRANCH).unwrap();
    assert_eq!(choice.remote.as_deref(), Some("origin"));
    assert!(!choice.ambiguous);
    assert_eq!(repo.remote_url("origin").unwrap(), Some(s(&remote)));
    assert_eq!(repo.remote_url("nope").unwrap(), None);
    assert_eq!(
        repo.remote_default_branch("origin").unwrap().as_deref(),
        Some("main")
    );
    assert!(repo.remote_has_branch("origin", "main").unwrap());
    assert!(!repo.remote_has_branch("origin", BRANCH).unwrap());
    assert!(repo.ref_exists("refs/heads/main").unwrap());
    assert!(!repo.ref_exists("refs/heads/matyan-data").unwrap());
    assert!(repo.resolve_ref("main").is_err(), "short names are refused");

    // Remote choice with several remotes and no origin.
    let multi = env.code_repo("multi", None);
    env.ok(&multi, &["remote", "add", "one", &s(&remote)]);
    env.ok(&multi, &["remote", "add", "two", &s(&remote)]);
    let mg = multi.join(".git");
    let mrepo = Repo::open(&env.git, &mg, env.opts(&mg.join("matyan/state"), "m")).unwrap();
    let c = mrepo.choose_remote(BRANCH).unwrap();
    assert_eq!((c.remote, c.ambiguous), (None, true));
    env.ok(&multi, &["config", "branch.matyan-data.remote", "two"]);
    let c = mrepo.choose_remote(BRANCH).unwrap();
    assert_eq!((c.remote.as_deref(), c.ambiguous), (Some("two"), false));
    let none = env.code_repo("none", None);
    let ng = none.join(".git");
    let nrepo = Repo::open(&env.git, &ng, env.opts(&ng.join("matyan/state"), "m")).unwrap();
    let c = nrepo.choose_remote(BRANCH).unwrap();
    assert_eq!((c.remote, c.ambiguous), (None, false));

    // S0: the data branch checked out in a worktree is reported.
    let db = repo
        .ensure_data_branch(BRANCH, Some("origin"), "matyan: init")
        .unwrap();
    assert_eq!(db.source, BranchSource::Created);
    assert!(repo.worktrees_on_branch(BRANCH).unwrap().is_empty());
    let data_wt = env.path("data-wt");
    env.ok(&code, &["worktree", "add", "-q", &s(&data_wt), BRANCH]);
    let found: Vec<PathBuf> = repo.worktrees_on_branch(BRANCH).unwrap();
    assert_eq!(found, vec![data_wt]);
    let again = repo
        .ensure_data_branch(BRANCH, Some("origin"), "matyan: init")
        .unwrap();
    assert_eq!(again.source, BranchSource::Existing);
    assert_eq!(again.tip, db.tip);
}

both_formats!(
    leaves_user_state_untouched,
    fresh_clone_takes_the_remote_branch,
    single_branch_clone_merges_unrelated_histories,
    discovery_helpers,
);
