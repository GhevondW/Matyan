//! Repo mode: a bare clone of a separate data repo that may hold many projects (runtime.md
//! sections 2 and 12).

mod common;

use common::*;
use matyan_git::{FetchOutcome, ObjectFormat, PushKind, Relation};

fn bare_clone_of_an_empty_remote(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let remote = env.bare_remote("data.git");
    let a = Machine::repo_mode(&env, &remote, "a");
    assert!(a.repo.is_bare().unwrap());
    assert_eq!(a.repo.object_format(), format, "the clone keeps the format");
    assert_eq!(a.branch, "main", "init.defaultBranch for an empty remote");
    assert_eq!(a.tip(), None);
    assert_eq!(
        a.repo.fetch_branch("origin", &a.branch).unwrap(),
        FetchOutcome::NoRemoteBranch
    );
    assert_eq!(a.repo.remote_default_branch("origin").unwrap(), None);

    // The first commit has no parent and holds the project's .gitattributes.
    a.add_project("alpha");
    let root = a.tip().unwrap();
    let parents = a
        .repo
        .command(["show", "-s", "--format=%P", root.as_str()])
        .run()
        .unwrap()
        .stdout_text();
    assert_eq!(parents.trim(), "");
    assert_eq!(
        a.tree_paths().into_iter().collect::<Vec<_>>(),
        ["alpha/.gitattributes"]
    );
    a.write_change("alpha", "a1");
    let rep = a.sync().unwrap();
    assert_eq!(rep.push, Some(PushKind::Created));
    assert_eq!(rep.pushed, 1);
    assert_eq!(
        env.ok(&remote, &["rev-parse", "refs/heads/main"]),
        a.tip().unwrap().to_string()
    );

    // A second machine clones the now populated remote.
    let b = Machine::repo_mode(&env, &remote, "b");
    assert_eq!(b.tip(), a.tip());
    assert_converged(&a, &b);
    assert_eq!(
        b.repo.remote_default_branch("origin").unwrap().as_deref(),
        Some("main")
    );
}

fn bare_clone_of_a_populated_remote(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let remote = env.bare_remote("data.git");
    let a = Machine::repo_mode(&env, &remote, "a");
    a.add_project("alpha");
    a.write_change("alpha", "a1");
    a.sync().unwrap();

    let b = Machine::repo_mode(&env, &remote, "b");
    assert_eq!(b.repo.object_format(), format);
    assert_eq!(
        b.repo.resolve_ref("refs/remotes/origin/main").unwrap(),
        a.tip(),
        "the first fetch created the tracking ref"
    );
    assert_eq!(b.data_files(), a.data_files());
    // b starts a second project in the same data repo and adds to the first.
    b.add_project("beta");
    let pb1 = b.write_change("beta", "b1");
    let pb2 = b.write_change("alpha", "b2");
    let pa2 = a.write_change("alpha", "a2");
    a.sync().unwrap();
    let rep = b.sync().unwrap();
    assert_eq!(rep.merge.as_deref(), Some("merged"));
    assert_eq!(rep.received, [pa2]);
    assert_eq!(rep.push, Some(PushKind::FastForward));

    // a sees the new project's .gitattributes as a non-op addition.
    let FetchOutcome::Fetched { tip: r, .. } = a.repo.fetch_branch("origin", "main").unwrap()
    else {
        panic!()
    };
    let inc = a.repo.inspect_incoming(&a.tip().unwrap(), &r).unwrap();
    assert_eq!(inc.relation, Relation::FastForward);
    let non_op: Vec<&str> = inc.changes.non_op.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(non_op, ["beta/.gitattributes"]);
    let rep = a.sync().unwrap();
    assert_eq!(rep.merge.as_deref(), Some("fast-forward"));
    let mut received = rep.received.clone();
    received.sort();
    let mut want = vec![pb1, pb2];
    want.sort();
    assert_eq!(received, want);
    assert_converged(&a, &b);
    assert!(
        !a.file("beta/.gitattributes").exists(),
        "non-op paths are not materialized"
    );
    assert_eq!(a.repo.head_branch().unwrap().as_deref(), Some("main"));
}

both_formats!(
    bare_clone_of_an_empty_remote,
    bare_clone_of_a_populated_remote
);
