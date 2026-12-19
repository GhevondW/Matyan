//! The sync steps of runtime.md section 10 across several "machines" sharing local bare
//! remotes: P-commit, fetch, the gate, union merges, push outcomes and status.

mod common;

use std::path::Path;

use common::*;
use matyan_git::{
    CommitOutcome, CommitRequest, DirMismatch, FetchOutcome, GitError, IndexRecord, MergeOutcome,
    MergeRequest, ObjectFormat, ObjectId, PushKind, PushOutcome, RejectReason, Relation,
    RemoteFailure, Repo, mode,
};

fn parents(m: &Machine, commit: &ObjectId) -> Vec<String> {
    let out = m
        .repo
        .command(["show", "-s", "--format=%P", commit.as_str()])
        .run()
        .unwrap();
    out.stdout_text()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

fn subject(m: &Machine, commit: &ObjectId) -> String {
    let out = m
        .repo
        .command(["show", "-s", "--format=%s", commit.as_str()])
        .run()
        .unwrap();
    out.stdout_text().trim().to_string()
}

/// A bare clone of `remote` that commits arbitrary records onto `matyan-data` and pushes
/// them: a careless human or a buggy client on another machine.
fn tamper(
    env: &TestEnv,
    remote: &Path,
    tag: &str,
    records: impl FnOnce(&Repo, &ObjectId) -> Vec<IndexRecord>,
) -> ObjectId {
    let base = env.path(&format!("tamper-{tag}"));
    let repo = env
        .git
        .clone_bare(&s(remote), &base.join("git"), env.opts(&base, "tamper"))
        .unwrap();
    let tip = repo.resolve_ref("refs/heads/matyan-data").unwrap().unwrap();
    let recs = records(&repo, &tip);
    let out = repo
        .commit_records(&CommitRequest {
            branch: BRANCH,
            index_file: &base.join("data.index"),
            parent: Some(&tip),
            records: &recs,
            message: "tamper",
        })
        .unwrap();
    let CommitOutcome::Committed { commit } = out else {
        panic!("moved")
    };
    let pushed = repo.push_branch("origin", &commit, BRANCH).unwrap();
    assert!(matches!(pushed, PushOutcome::Pushed { .. }), "{pushed:?}");
    commit
}

fn two_machines(env: &TestEnv) -> (std::path::PathBuf, Machine, Machine) {
    let remote = env.bare_remote("remote.git");
    let code_a = env.code_repo("code-a", Some(&remote));
    let a = Machine::branch_mode(env, &code_a, "a");
    a.write_change("", "a0");
    a.sync().unwrap();
    let code_b = env.clone(&remote, "code-b", &[]);
    let b = Machine::branch_mode(env, &code_b, "b");
    (remote, a, b)
}

fn p_commit_of_new_files(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let code = env.code_repo("code", None);
    let a = Machine::branch_mode(&env, &code, "a");
    assert_eq!(a.remote, None);
    let root = a.tip().unwrap();
    assert_eq!(root.as_str().len(), format.hex_len());
    assert!(parents(&a, &root).is_empty(), "root commit has no parent");
    assert_eq!(subject(&a, &root), "matyan: init project demo (a)");
    assert_eq!(
        a.tree_paths().into_iter().collect::<Vec<_>>(),
        [".gitattributes"]
    );

    let p1 = a.write_change("", "x1");
    let p2 = a.write_change("", "x2");
    // A temp file of the write path is never committed.
    a.write_file("ops/2026-12/.half-written.json.tmp", b"{");
    let (c, n) = a.commit_pending().unwrap();
    assert_eq!(n, 2);
    assert_eq!(parents(&a, &c), [root.to_string()]);
    assert_eq!(subject(&a, &c), "matyan: 2 changes from a");
    let paths = a.tree_paths();
    assert!(paths.contains(&p1) && paths.contains(&p2));
    assert_eq!(paths.len(), 3);
    assert!(a.commit_pending().is_none(), "nothing pending");
    let rep = a.sync().unwrap();
    assert_eq!(
        (rep.committed, rep.push),
        (0, None),
        "no remote: commit only"
    );

    // Compare-and-set: a commit built on a stale parent is refused.
    let blob = a.repo.hash_bytes(b"{\"late\":1}\n", true).unwrap();
    let late = [IndexRecord::file("ops/2026-12/late.json", blob)];
    let req = CommitRequest {
        branch: BRANCH,
        index_file: &a.index_file(),
        parent: Some(&root),
        records: &late,
        message: "late",
    };
    assert_eq!(
        a.repo.commit_records(&req).unwrap(),
        CommitOutcome::RefMoved {
            current: Some(c.clone())
        }
    );
    let create = CommitRequest {
        parent: None,
        ..req.clone()
    };
    assert_eq!(
        a.repo.commit_records(&create).unwrap(),
        CommitOutcome::RefMoved {
            current: Some(c.clone())
        },
        "create-only refuses an existing branch"
    );
    let empty = CommitRequest {
        records: &[],
        parent: Some(&c),
        ..req.clone()
    };
    assert!(matches!(
        a.repo.commit_records(&empty),
        Err(GitError::InvalidInput(_))
    ));
    assert!(matches!(
        a.repo.hash_files(&["relative/path".into()], false),
        Err(GitError::InvalidInput(_))
    ));

    // A stale lock of the scratch index (a killed git) does not block the next commit.
    std::fs::write(a.lock_dir.join("data.index.lock"), b"").unwrap();
    a.write_change("", "x3");
    let (c3, _) = a.commit_pending().unwrap();
    assert_eq!(parents(&a, &c3), [c.to_string()]);
    assert!(!a.lock_dir.join("data.index.lock").exists());

    // Status without a remote: everything is unpushed.
    let st = a.repo.branch_status(BRANCH, None).unwrap();
    assert_eq!(
        (st.ahead, st.behind, st.unpushed, st.incoming),
        (3, 0, 3, 0)
    );
    assert_eq!(st.tracking, None);

    // doctor: committed files that differ from the data dir.
    assert!(
        a.repo
            .compare_with_dir(&c3, &a.data_dir)
            .unwrap()
            .is_empty()
    );
    std::fs::write(a.file(&p1), b"{\"edited\":true}\n").unwrap();
    std::fs::remove_file(a.file(&p2)).unwrap();
    let mism = a.repo.compare_with_dir(&c3, &a.data_dir).unwrap();
    let kinds: Vec<(&str, bool)> = mism
        .iter()
        .map(|(p, k)| (p.as_str(), matches!(k, DirMismatch::Missing)))
        .collect();
    let mut want = vec![(p1.as_str(), false), (p2.as_str(), true)];
    want.sort();
    assert_eq!(kinds, want);
    assert!(matches!(
        mism.iter().find(|(p, _)| *p == p1).unwrap().1,
        DirMismatch::Differs { .. }
    ));
}

fn rejected_push_then_fetch_merge_push(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let (_remote, a, b) = two_machines(&env);
    let base = a.tip().unwrap();
    assert_eq!(b.tip(), Some(base.clone()));

    let pa = a.write_change("", "a1");
    let pb = b.write_change("", "b1");
    let (ca, _) = a.commit_pending().unwrap();
    let (cb, _) = b.commit_pending().unwrap();

    // A pushes first; B is rejected.
    let out = a.repo.push_branch("origin", &ca, BRANCH).unwrap();
    assert_eq!(
        out,
        PushOutcome::Pushed {
            kind: PushKind::FastForward,
            tracking_updated: true
        }
    );
    assert_eq!(
        a.repo
            .resolve_ref("refs/remotes/origin/matyan-data")
            .unwrap(),
        Some(ca.clone())
    );
    match b.repo.push_branch("origin", &cb, BRANCH).unwrap() {
        PushOutcome::Behind { reason, .. } => {
            assert!(
                reason == "fetch first" || reason == "non-fast-forward",
                "{reason}"
            )
        }
        other => panic!("expected a rejection, got {other:?}"),
    }
    assert_eq!(
        b.repo
            .resolve_ref("refs/remotes/origin/matyan-data")
            .unwrap(),
        Some(base.clone()),
        "a rejected push leaves the tracking ref alone"
    );

    // B fetches, inspects (only additions), validates, union-merges and pushes.
    let fetched = b.repo.fetch_branch("origin", BRANCH).unwrap();
    assert_eq!(
        fetched,
        FetchOutcome::Fetched {
            tip: ca.clone(),
            previous: Some(base.clone()),
            rewritten: false
        }
    );
    let inc = b.repo.inspect_incoming(&cb, &ca).unwrap();
    assert_eq!(inc.relation, Relation::Diverged);
    assert_eq!(inc.bases, std::slice::from_ref(&base));
    assert!(inc.is_clean());
    assert!(inc.changes.non_op.is_empty());
    let added: Vec<&str> = inc
        .changes
        .additions
        .iter()
        .map(|x| x.path.as_str())
        .collect();
    assert_eq!(added, [pa.as_str()]);
    assert_eq!(inc.changes.additions[0].mode, mode::REGULAR);
    let ids: Vec<ObjectId> = inc
        .changes
        .additions
        .iter()
        .map(|x| x.blob.clone())
        .collect();
    for blob in b.repo.blobs(&ids) {
        assert!(looks_valid(&blob.unwrap().data));
    }
    let merged = b
        .repo
        .merge_incoming(&MergeRequest {
            branch: BRANCH,
            index_file: &b.index_file(),
            incoming: &inc,
            apply_non_op: true,
            message: "matyan: merge origin/matyan-data",
        })
        .unwrap();
    let MergeOutcome::Merged { commit: m } = merged else {
        panic!("expected a merge commit, got {merged:?}")
    };
    assert_eq!(parents(&b, &m), [cb.to_string(), ca.to_string()]);
    assert_eq!(subject(&b, &m), "matyan: merge origin/matyan-data");
    assert_eq!(b.reconcile(), std::slice::from_ref(&pa));
    let out = b.repo.push_branch("origin", &m, BRANCH).unwrap();
    assert!(matches!(
        out,
        PushOutcome::Pushed {
            kind: PushKind::FastForward,
            ..
        }
    ));
    assert_eq!(
        b.repo.op_additions(Some(&ca), &m).unwrap(),
        std::slice::from_ref(&pb)
    );

    // A fast-forwards; both end with identical trees.
    let rep = a.sync().unwrap();
    assert_eq!(rep.merge.as_deref(), Some("fast-forward"));
    assert_eq!(rep.received, [pb]);
    assert_eq!(a.tip(), Some(m));
    assert_converged(&a, &b);

    // A second push of the same commit is up to date.
    let out = a
        .repo
        .push_branch("origin", &a.tip().unwrap(), BRANCH)
        .unwrap();
    assert!(matches!(
        out,
        PushOutcome::Pushed {
            kind: PushKind::UpToDate,
            ..
        }
    ));
}

fn sync_retries_after_rejection(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let (_remote, a, b) = two_machines(&env);
    for i in 0..3 {
        a.write_change("", &format!("a-{i}"));
        b.write_change("", &format!("b-{i}"));
        a.sync().unwrap();
        let rep = b.sync().unwrap();
        assert_eq!(rep.merge.as_deref(), Some("merged"));
        assert_eq!(rep.push, Some(PushKind::FastForward));
    }
    a.sync().unwrap();
    assert_converged(&a, &b);
    assert_eq!(a.data_files().len(), 7);
}

fn unrelated_histories(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let remote = env.bare_remote("remote.git");
    let code_a = env.code_repo("code-a", Some(&remote));
    let code_b = env.clone(&remote, "code-b", &[]);
    // Both initialize before either syncs: two root commits.
    let a = Machine::branch_mode(&env, &code_a, "a");
    let b = Machine::branch_mode(&env, &code_b, "b");
    assert_eq!(source(&a), matyan_git::BranchSource::Created);
    assert_eq!(source(&b), matyan_git::BranchSource::Created);
    assert_ne!(a.tip(), b.tip());
    let pa = a.write_change("", "a1");
    b.write_change("", "b1");
    assert_eq!(a.sync().unwrap().push, Some(PushKind::Created));

    b.commit_pending().unwrap();
    let r = match b.repo.fetch_branch("origin", BRANCH).unwrap() {
        FetchOutcome::Fetched { tip, previous, .. } => {
            assert_eq!(previous, None);
            tip
        }
        other => panic!("{other:?}"),
    };
    let inc = b.repo.inspect_incoming(&b.tip().unwrap(), &r).unwrap();
    assert_eq!(inc.relation, Relation::Diverged);
    assert!(inc.bases.is_empty(), "no merge base");
    assert!(inc.is_clean());
    let added: Vec<&str> = inc
        .changes
        .additions
        .iter()
        .map(|x| x.path.as_str())
        .collect();
    assert_eq!(added, [pa.as_str()]);
    // The other root's .gitattributes is a non-op addition with the same bytes.
    assert_eq!(inc.changes.non_op.len(), 1);
    assert_eq!(inc.changes.non_op[0].path, ".gitattributes");

    let rep = b.sync().unwrap();
    assert_eq!(rep.merge.as_deref(), Some("merged"));
    assert_eq!(rep.push, Some(PushKind::FastForward));
    let rep = a.sync().unwrap();
    assert_eq!(rep.merge.as_deref(), Some("fast-forward"));
    assert_converged(&a, &b);
    assert_eq!(a.tree_paths().len(), 3);
}

fn incoming_modification_and_deletion_are_rejected(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let (remote, a, b) = two_machines(&env);
    let p1 = a.write_change("", "one");
    let p2 = a.write_change("", "two");
    a.sync().unwrap();
    b.sync().unwrap();
    let before = a.tip().unwrap();

    let (q1, q2) = (p1.clone(), p2.clone());
    tamper(&env, &remote, "1", |repo, tip| {
        let edited = repo.hash_bytes(b"{\"tampered\":true}\n", true).unwrap();
        let link = repo.hash_bytes(b"../elsewhere", true).unwrap();
        let readme = repo.hash_bytes(b"notes\n", true).unwrap();
        vec![
            IndexRecord::file(q1, edited),
            IndexRecord::Remove { path: q2 },
            IndexRecord::Add {
                mode: mode::SYMLINK,
                id: link,
                path: "ops/2026-12/link.json".into(),
            },
            IndexRecord::Add {
                mode: mode::GITLINK,
                id: tip.clone(),
                path: "ops/sub".into(),
            },
            IndexRecord::file("README.md", readme),
        ]
    });

    let FetchOutcome::Fetched { tip: r, .. } = a.repo.fetch_branch("origin", BRANCH).unwrap()
    else {
        panic!()
    };
    let inc = a.repo.inspect_incoming(&before, &r).unwrap();
    assert_eq!(inc.relation, Relation::FastForward);
    assert!(!inc.is_clean());
    let mut got: Vec<(String, RejectReason)> = inc
        .changes
        .rejected
        .iter()
        .map(|x| (x.path.clone(), x.reason))
        .collect();
    got.sort();
    let mut want = vec![
        (p1.clone(), RejectReason::Modified),
        (p2.clone(), RejectReason::Deleted),
        ("ops/2026-12/link.json".to_string(), RejectReason::Symlink),
        ("ops/sub".to_string(), RejectReason::Submodule),
    ];
    want.sort();
    assert_eq!(got, want);
    assert!(inc.changes.additions.is_empty());
    let non_op: Vec<&str> = inc.changes.non_op.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(non_op, ["README.md"]);

    // The merge is refused and nothing local moves.
    let err = a
        .repo
        .merge_incoming(&MergeRequest {
            branch: BRANCH,
            index_file: &a.index_file(),
            incoming: &inc,
            apply_non_op: true,
            message: "m",
        })
        .unwrap_err();
    assert!(matches!(err, GitError::InvalidInput(_)), "{err}");
    assert!(matches!(a.sync(), Err(SyncError::Gate(r)) if r.len() == 4));
    assert_eq!(a.tip(), Some(before));
    assert!(a.file(&p2).exists());
}

fn gate_judges_the_net_diff(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let (remote, a, _b) = two_machines(&env);
    let bad = change_path("", "bad");
    let bad2 = bad.clone();
    tamper(&env, &remote, "1", |repo, _| {
        let blob = repo.hash_bytes(b"{\"INVALID\":1}\n", true).unwrap();
        vec![IndexRecord::file(bad2, blob)]
    });
    match a.sync() {
        Err(SyncError::InvalidBlobs(paths)) => assert_eq!(paths, std::slice::from_ref(&bad)),
        other => panic!("expected invalid blobs, got {other:?}"),
    }
    // The remote deletes the bad file with a normal commit: the net diff is clean.
    let bad3 = bad.clone();
    tamper(&env, &remote, "2", |_, _| {
        vec![IndexRecord::Remove { path: bad3 }]
    });
    let rep = a.sync().unwrap();
    assert_eq!(rep.merge.as_deref(), Some("fast-forward"));
    assert!(rep.received.is_empty());
    assert!(!a.tree_paths().contains(&bad));
}

fn rewritten_remote_is_detected_and_repaired(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let (remote, a, b) = two_machines(&env);
    let c1 = a.tip().unwrap();
    let dropped = a.write_change("", "dropped");
    a.sync().unwrap();
    // Someone force-pushes the branch back to c1 plus a new file.
    env.ok(
        &remote,
        &["update-ref", "refs/heads/matyan-data", c1.as_str()],
    );
    let x = change_path("", "x");
    let x2 = x.clone();
    // b's clone still sits at c1, so its commit has c1 as parent.
    let blob = b.repo.hash_bytes(b"{\"x\":1}\n", true).unwrap();
    let out = b
        .repo
        .commit_records(&CommitRequest {
            branch: BRANCH,
            index_file: &b.index_file(),
            parent: Some(&c1),
            records: &[IndexRecord::file(x2, blob)],
            message: "rewrite",
        })
        .unwrap();
    let CommitOutcome::Committed { commit: cx } = out else {
        panic!()
    };
    assert!(matches!(
        b.repo.push_branch("origin", &cx, BRANCH).unwrap(),
        PushOutcome::Pushed { .. }
    ));

    let rep = a.sync().unwrap();
    assert!(rep.rewritten, "remote_rewritten");
    assert_eq!(rep.merge.as_deref(), Some("merged"));
    assert_eq!(rep.received, std::slice::from_ref(&x));
    assert_eq!(rep.push, Some(PushKind::FastForward));
    // The union merge put the dropped file back on the remote.
    let remote_tree = env.ok(
        &remote,
        &["ls-tree", "-r", "--name-only", "refs/heads/matyan-data"],
    );
    assert!(remote_tree.lines().any(|l| l == dropped));
    assert!(remote_tree.lines().any(|l| l == x));
}

fn criss_cross_with_two_merge_bases(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let (_remote, x, y) = two_machines(&env);
    let px = x.write_change("", "x1");
    let py = y.write_change("", "y1");
    let (cx, _) = x.commit_pending().unwrap();
    let (cy, _) = y.commit_pending().unwrap();
    // Each machine fetches the other's commit directly, then merges it.
    env.ok(
        x.repo.git_dir(),
        &["remote", "add", "y", &s(y.repo.git_dir())],
    );
    env.ok(
        y.repo.git_dir(),
        &["remote", "add", "x", &s(x.repo.git_dir())],
    );
    let FetchOutcome::Fetched { tip: got_y, .. } = x.repo.fetch_branch("y", BRANCH).unwrap() else {
        panic!()
    };
    let FetchOutcome::Fetched { tip: got_x, .. } = y.repo.fetch_branch("x", BRANCH).unwrap() else {
        panic!()
    };
    assert_eq!((&got_x, &got_y), (&cx, &cy));
    for (m, r, label) in [(&x, &got_y, "merge y"), (&y, &got_x, "merge x")] {
        let inc = m.repo.inspect_incoming(&m.tip().unwrap(), r).unwrap();
        assert!(inc.is_clean());
        let out = m
            .repo
            .merge_incoming(&MergeRequest {
                branch: BRANCH,
                index_file: &m.index_file(),
                incoming: &inc,
                apply_non_op: true,
                message: label,
            })
            .unwrap();
        assert!(matches!(out, MergeOutcome::Merged { .. }));
        m.reconcile();
    }
    assert_eq!(x.tree_id(), y.tree_id());
    assert_ne!(x.tip(), y.tip());
    // Through the shared remote the two merges meet: two merge bases.
    x.sync().unwrap();
    let FetchOutcome::Fetched { tip: r, .. } = y.repo.fetch_branch("origin", BRANCH).unwrap()
    else {
        panic!()
    };
    let inc = y.repo.inspect_incoming(&y.tip().unwrap(), &r).unwrap();
    assert_eq!(inc.relation, Relation::Diverged);
    let mut bases = inc.bases.clone();
    bases.sort();
    let mut want = vec![cx.clone(), cy.clone()];
    want.sort();
    assert_eq!(bases, want);
    assert!(inc.is_clean());
    let added: Vec<&str> = inc
        .changes
        .additions
        .iter()
        .map(|a| a.path.as_str())
        .collect();
    let mut want_added = vec![px.as_str(), py.as_str()];
    want_added.sort();
    assert_eq!(added, want_added, "the union over both bases");
    y.sync().unwrap();
    x.sync().unwrap();
    assert_converged(&x, &y);
}

fn status_counts(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let remote = env.bare_remote("remote.git");
    let code_a = env.code_repo("code-a", Some(&remote));
    let a = Machine::branch_mode(&env, &code_a, "a");
    let st = |m: &Machine| {
        let s = m.repo.branch_status(BRANCH, Some("origin")).unwrap();
        (s.ahead, s.behind, s.unpushed, s.incoming)
    };
    a.write_change("", "a1");
    a.write_change("", "a2");
    a.commit_pending().unwrap();
    assert_eq!(st(&a), (2, 0, 2, 0), "never pushed: no tracking ref");
    a.sync().unwrap();
    assert_eq!(st(&a), (0, 0, 0, 0));

    let code_b = env.clone(&remote, "code-b", &[]);
    let b = Machine::branch_mode(&env, &code_b, "b");
    b.write_change("", "b1");
    b.sync().unwrap();
    // As of the last fetch, a sees nothing; after a fetch it sees one incoming change.
    assert_eq!(st(&a), (0, 0, 0, 0));
    a.repo.fetch_branch("origin", BRANCH).unwrap();
    assert_eq!(st(&a), (0, 1, 0, 1));
    a.write_change("", "a3");
    a.commit_pending().unwrap();
    assert_eq!(st(&a), (1, 1, 1, 1));
    let refs = a
        .repo
        .read_refs(&[
            "refs/heads/matyan-data",
            "refs/remotes/origin/matyan-data",
            "refs/heads/nope",
        ])
        .unwrap();
    assert_eq!(refs.len(), 2);
    a.sync().unwrap();
    assert_eq!(st(&a), (0, 0, 0, 0));
}

fn pre_receive_hook_rejects(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let remote = env.bare_remote("remote.git");
    let code = env.code_repo("code", Some(&remote));
    env.hook(
        &remote,
        "pre-receive",
        "echo 'denied by policy' >&2\nexit 1",
    );
    let a = Machine::branch_mode(&env, &code, "a");
    a.write_change("", "a1");
    match a.sync() {
        Err(SyncError::Refused { reason, stderr }) => {
            assert_eq!(reason, "pre-receive hook declined");
            assert!(stderr.contains("denied by policy"), "{stderr}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(
        a.repo
            .resolve_ref("refs/remotes/origin/matyan-data")
            .unwrap(),
        None
    );
    // The local commit stays.
    assert_eq!(a.data_files().len(), 1);
    assert_eq!(a.tree_paths().len(), 2);
}

fn unreachable_remotes_are_errors(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let code = env.code_repo("code", None);
    let missing = env.path("missing.git");
    env.ok(&code, &["remote", "add", "origin", &s(&missing)]);
    let a = Machine::branch_mode(&env, &code, "a");
    let tip = a.tip().unwrap();
    let err = a.repo.fetch_branch("origin", BRANCH).unwrap_err();
    assert_eq!(err.remote_failure(), RemoteFailure::Error);
    assert!(
        err.stderr_tail(5)
            .contains("does not appear to be a git repository"),
        "{err}"
    );
    let err = a.repo.push_branch("origin", &tip, BRANCH).unwrap_err();
    assert_eq!(err.remote_failure(), RemoteFailure::Error);
    // A closed local port: offline.
    env.ok(
        &code,
        &["remote", "add", "closed", "http://127.0.0.1:9/repo.git"],
    );
    let err = a.repo.fetch_branch("closed", BRANCH).unwrap_err();
    assert_eq!(err.remote_failure(), RemoteFailure::Offline, "{err}");
    // Argument injection through a remote name is refused before git runs.
    assert!(matches!(
        a.repo.fetch_branch("--upload-pack=touch x", BRANCH),
        Err(GitError::InvalidInput(_))
    ));
}

fn empty_remote_branch_is_created_by_push(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let remote = env.bare_remote("remote.git");
    let code = env.code_repo("code", Some(&remote));
    let a = Machine::branch_mode(&env, &code, "a");
    assert_eq!(
        a.repo.fetch_branch("origin", BRANCH).unwrap(),
        FetchOutcome::NoRemoteBranch
    );
    let tip = a.tip().unwrap();
    let out = a.repo.push_branch("origin", &tip, BRANCH).unwrap();
    assert_eq!(
        out,
        PushOutcome::Pushed {
            kind: PushKind::Created,
            tracking_updated: true
        }
    );
    assert_eq!(
        env.ok(&remote, &["rev-parse", "refs/heads/matyan-data"]),
        tip.to_string()
    );
}

both_formats!(
    p_commit_of_new_files,
    rejected_push_then_fetch_merge_push,
    sync_retries_after_rejection,
    unrelated_histories,
    incoming_modification_and_deletion_are_rejected,
    gate_judges_the_net_diff,
    rewritten_remote_is_detected_and_repaired,
    criss_cross_with_two_merge_bases,
    status_counts,
    pre_receive_hook_rejects,
    unreachable_remotes_are_errors,
    empty_remote_branch_is_created_by_push,
);
