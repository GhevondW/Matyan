//! Repo mode (runtime.md sections 2 and 12): pointer manifests to a separate data repo, the
//! bare clone under `$MATYAN_HOME/repos/<h>/`, several projects in one data repo sharing one
//! data dir and lock dir, the first sync when the remote was empty, and a data repo created with
//! a README.

#[path = "common/machines.rs"]
mod machines;

use machines::{Machine, World, assert_converged};
use matyan_engine::*;

fn create(e: &mut Engine, title: &str) -> String {
    e.create(&CreateRequest {
        title: title.into(),
        ..Default::default()
    })
    .unwrap()
    .ticket
    .id
}

fn titles(m: &Machine) -> Vec<String> {
    let mut v: Vec<String> = m
        .human()
        .list(&ListFilter {
            all: true,
            ..Default::default()
        })
        .unwrap()
        .tickets
        .into_iter()
        .map(|t| t.title)
        .collect();
    v.sort();
    v
}

/// A machine with a pointer manifest to `repo:<data remote>#<path>` in `code-<name>-<project>`.
fn pointer(w: &World, name: &str, path: &str, project: &str) -> Machine {
    let dir = w.root.join(format!("code-{name}-{project}"));
    std::fs::create_dir_all(&dir).unwrap();
    let m = w.machine_at(name, dir);
    let text = format!(
        "matyan = 1\nproject = \"{project}\"\nprefix = \"{}\"\ndata = 'repo:{}#{path}'\n",
        &project[..2],
        w.data_remote.display()
    );
    std::fs::write(m.code.join(".matyan.toml"), text).unwrap();
    m
}

fn repo_mode(format: &'static str) {
    let w = World::new(format);
    let ms = w.repo_machines(&["r1", "r2"], "demo", "demo");
    let (r1, r2) = (&ms[0], &ms[1]);
    let e = r1.human();
    let locs = e.locations().clone();
    drop(e);
    assert!(locs.git_dir.as_ref().unwrap().starts_with(&r1.home));
    assert!(locs.git_dir.as_ref().unwrap().join("HEAD").exists());
    assert_eq!(locs.project_dir, locs.data_dir.join("demo"));

    let head = w.git(&r2.code, &["rev-parse", "HEAD"]);
    let status = w.git(&r2.code, &["status", "--porcelain"]);
    create(&mut r1.human(), "From r1");
    create(&mut r2.human(), "From r2");
    r1.sync().unwrap();
    let rb = r2.sync().unwrap();
    assert_eq!(rb.received, 1);
    assert_eq!(rb.pushed, 1);
    r1.sync().unwrap();
    assert_eq!(titles(r1), vec!["From r1", "From r2"]);
    assert_converged(&ms);
    // The code repo that holds the pointer manifest is untouched.
    assert_eq!(w.git(&r2.code, &["rev-parse", "HEAD"]), head);
    assert_eq!(w.git(&r2.code, &["status", "--porcelain"]), status);
    // The data repo holds the project directory with its .gitattributes and the changes.
    let tree = w.git(&w.data_remote, &["ls-tree", "-r", "--name-only", "main"]);
    assert!(tree.lines().any(|l| l == "demo/.gitattributes"), "{tree}");
    assert_eq!(
        tree.lines().filter(|l| l.starts_with("demo/ops/")).count(),
        2
    );
}

#[test]
fn repo_mode_sha1() {
    repo_mode("sha1");
}

#[test]
fn repo_mode_sha256() {
    repo_mode("sha256");
}

#[test]
fn two_projects_in_one_data_repo_with_a_readme() {
    let w = World::new("sha1");
    // The data repo was created with a README on main.
    let seed = w.root.join("seed");
    w.git(
        &w.root,
        &[
            "clone",
            "-q",
            w.data_remote.to_str().unwrap(),
            seed.to_str().unwrap(),
        ],
    );
    std::fs::write(seed.join("README.md"), "# Tickets\n").unwrap();
    w.git(&seed, &["add", "README.md"]);
    w.git(&seed, &["commit", "-q", "-m", "README"]);
    w.git(&seed, &["push", "-q", "origin", "main"]);

    let data = |p: &str| format!("repo:{}#{p}", w.data_remote.display());
    let m1_alpha = w.machine_at("m1", w.root.join("m1-alpha"));
    std::fs::create_dir_all(&m1_alpha.code).unwrap();
    m1_alpha.init_project(&data("alpha"), "alpha");
    let m1_beta = w.machine_at("m1", w.root.join("m1-beta"));
    std::fs::create_dir_all(&m1_beta.code).unwrap();
    m1_beta.init_project(&data("beta"), "beta");
    // One clone, one data dir and one lock dir for both projects; a state dir each.
    let la = m1_alpha.human().locations().clone();
    let lb = m1_beta.human().locations().clone();
    assert_eq!(la.git_dir, lb.git_dir);
    assert_eq!(la.data_dir, lb.data_dir);
    assert_eq!(la.lock_dir, lb.lock_dir);
    assert_ne!(la.state_dir, lb.state_dir);

    create(&mut m1_alpha.human(), "alpha one");
    create(&mut m1_beta.human(), "beta one");
    // One sync covers both projects.
    let r = m1_alpha.sync().unwrap();
    assert_eq!(r.committed, 2, "{r:?}");
    assert_eq!(r.pushed, 2);
    assert_eq!(m1_beta.human().sync_state().unwrap().pending, 0);

    let m2_alpha = pointer(&w, "m2", "alpha", "alpha");
    m2_alpha.human().trust().unwrap();
    let m2_beta = pointer(&w, "m2", "beta", "beta");
    m2_beta.human().trust().unwrap();
    assert_eq!(titles(&m2_alpha), vec!["alpha one"]);
    assert_eq!(titles(&m2_beta), vec!["beta one"]);

    create(&mut m2_beta.human(), "beta two");
    let r = m2_alpha.sync().unwrap();
    assert_eq!(r.committed, 1);
    // m1 syncs beta: receives m2's beta change, and alpha's index is not disturbed.
    let r = m1_beta.sync().unwrap();
    assert_eq!(r.received, 1);
    assert_eq!(titles(&m1_beta), vec!["beta one", "beta two"]);
    assert_eq!(titles(&m1_alpha), vec!["alpha one"]);
    assert_eq!(m1_beta.human().sync_state().unwrap().pending, 0);

    // m1 writes to beta and syncs alpha; m2's beta, opened before, gets the file marked
    // committed in its own index.
    create(&mut m1_beta.human(), "beta three");
    m1_alpha.sync().unwrap();
    m2_alpha.sync().unwrap();
    assert_eq!(m2_beta.human().sync_state().unwrap().pending, 0);
    assert_eq!(titles(&m2_beta), vec!["beta one", "beta three", "beta two"]);
    assert_converged(&[m1_alpha.clone(), m2_alpha.clone()]);
    assert_converged(&[m1_beta.clone(), m2_beta.clone()]);

    // The README stays in the data repo and is never materialized.
    let tree = w.git(&w.data_remote, &["ls-tree", "--name-only", "main"]);
    assert!(tree.lines().any(|l| l == "README.md"), "{tree}");
    assert!(!la.data_dir.join("README.md").exists());
}

#[test]
fn the_first_sync_after_an_empty_clone() {
    let w = World::new("sha1");
    let data = format!("repo:{}#demo", w.data_remote.display());
    let a = w.machine_at("a", w.root.join("a"));
    std::fs::create_dir_all(&a.code).unwrap();
    a.init_project(&data, "demo");
    let b = pointer(&w, "b", "demo", "demo");
    b.human().trust().unwrap();
    let c = pointer(&w, "c", "demo", "demo");
    c.human().trust().unwrap();
    // b and c cloned an empty remote: no data branch yet.
    assert!(b.human().sync_state().unwrap().branch.is_some());
    create(&mut a.human(), "From a");
    a.sync().unwrap();
    // b has no branch when R arrives: the gate with the empty tree, then B = R.
    let r = b.sync().unwrap();
    assert_eq!(r.received, 1, "{r:?}");
    assert_eq!(titles(&b), vec!["From a"]);
    // c wrote before its first sync: its own root commit, then unrelated histories.
    create(&mut c.human(), "From c");
    let r = c.sync().unwrap();
    assert_eq!((r.committed, r.received, r.pushed), (1, 1, 1), "{r:?}");
    a.sync().unwrap();
    b.sync().unwrap();
    let all = [a.clone(), b.clone(), c.clone()];
    assert_converged(&all);
    assert_eq!(titles(&a), vec!["From a", "From c"]);
}

#[test]
fn an_unreachable_data_repo_fails_on_first_open() {
    let w = World::new("sha1");
    let m = w.machine_at("x", w.root.join("x"));
    std::fs::create_dir_all(&m.code).unwrap();
    std::fs::write(
        m.code.join(".matyan.toml"),
        format!(
            "matyan = 1\nproject = \"demo\"\nprefix = \"mt\"\ndata = 'repo:{}#demo'\n",
            w.root.join("missing.git").display()
        ),
    )
    .unwrap();
    let err = m.try_open(None).unwrap_err();
    assert_eq!(err.code, ErrorCode::Sync, "{err}");
    assert!(err.message.contains("cannot clone"), "{}", err.message);
    // Nothing half-made is left behind.
    let repos = m.home.join("repos");
    if let Ok(rd) = std::fs::read_dir(&repos) {
        for d in rd.flatten() {
            assert!(!d.path().join("git").exists());
        }
    }
}
