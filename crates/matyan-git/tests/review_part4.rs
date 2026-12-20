//! Regression tests from the review of the git layer (ticket mt-bz15f): the gate and
//! P-reconcile refuse op paths that would leave the data dir, a case variant of `ops` is
//! never handed over for materialization, the union merge never drops our op files, refs
//! resolve exactly, the bare clone refuses option-like URLs and runs no hook, `link scan`
//! survives the user's `log.showSignature`, `hash-object` runs in bounded batches, and an odd
//! default branch name from the remote is refused.

mod common;

use std::path::PathBuf;

use common::*;
use matyan_git::{
    ATTRIBUTES_CONTENT, Addition, BranchSource, Changes, CommitOutcome, CommitRequest, DiffStatus,
    DirMismatch, FetchOutcome, GitError, Incoming, IndexRecord, LogRevs, MergeOutcome,
    MergeRequest, ObjectFormat, ObjectId, PushOutcome, RawEntry, RejectReason, Relation, Repo,
    is_op_path, mode,
};

/// The example change name of format.md section 4.2, under `ops/<month>/`.
const NAME: &str = "ops/2026-12/20261220T000112004Z-0-5863fa6b85651ef0daf64a4be6c1df6e.json";

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// Writes a tree with exactly these entries, in the given order, with `hash-object
/// --literally`: like a fetch (no `fetch.fsckObjects` by default), it accepts any name.
fn raw_tree(repo: &Repo, entries: &[(&str, &str, &ObjectId)]) -> ObjectId {
    let mut bytes = Vec::new();
    for (m, name, id) in entries {
        bytes.extend_from_slice(format!("{m} {name}\0").as_bytes());
        bytes.extend(unhex(id.as_str()));
    }
    let out = repo
        .command(["hash-object", "-t", "tree", "-w", "--literally", "--stdin"])
        .stdin(bytes)
        .run()
        .unwrap();
    ObjectId::parse(out.stdout_text().trim()).unwrap()
}

/// A tree holding one regular file at `path` (any segment names at all).
fn tree_with_file(repo: &Repo, path: &str, blob: &ObjectId) -> ObjectId {
    let segs: Vec<&str> = path.split('/').collect();
    let (leaf, dirs) = segs.split_last().unwrap();
    let mut id = raw_tree(repo, &[("100644", leaf, blob)]);
    for d in dirs.iter().rev() {
        id = raw_tree(repo, &[("40000", d, &id)]);
    }
    id
}

fn incoming_op_paths_that_leave_the_data_dir_are_rejected(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let bare = env.bare_remote("g.git");
    let lock = env.path("lock");
    let repo = Repo::open(&env.git, &bare, env.opts(&lock, "m")).unwrap();
    let h = repo
        .ensure_data_branch(BRANCH, None, "matyan: init")
        .unwrap()
        .tip;
    let blob = repo.hash_bytes(b"{\"v\":1}\n", true).unwrap();
    for bad in [
        format!("../../evil/{NAME}"),
        format!("p/../../{NAME}"),
        format!("./{NAME}"),
        // `update-index` would skip it in a union merge, a fast-forward would keep it.
        format!("p/.git/{NAME}"),
    ] {
        let tree = tree_with_file(&repo, &bad, &blob);
        let r = repo.commit_tree(&tree, &[&h], "evil").unwrap();
        // The P-gate.
        let inc = repo.inspect_incoming(&h, &r).unwrap();
        assert_eq!(inc.relation, Relation::FastForward);
        assert!(
            inc.changes.additions.is_empty(),
            "{bad}: {:?}",
            inc.changes.additions
        );
        assert!(
            inc.changes
                .rejected
                .iter()
                .any(|x| x.path == bad && x.reason == RejectReason::Unsupported),
            "{bad}: {:?}",
            inc.changes.rejected
        );
        let err = repo
            .merge_incoming(&MergeRequest {
                branch: BRANCH,
                index_file: &lock.join("data.index"),
                incoming: &inc,
                apply_non_op: false,
                message: "matyan: merge",
            })
            .unwrap_err();
        assert!(matches!(err, GitError::InvalidInput(_)), "{err}");
        // P-reconcile's diff, should such a commit become the tip.
        assert!(!repo.changes(Some(&h), &r).unwrap().is_clean(), "{bad}");
    }
    assert_eq!(
        repo.resolve_ref("refs/heads/matyan-data").unwrap(),
        Some(h),
        "the branch did not move"
    );
}

#[test]
fn unsafe_op_path_segments_are_rejected() {
    let z = ObjectFormat::Sha1.null_id();
    let a = ObjectId::parse(&"a".repeat(40)).unwrap();
    let entry = |path: &str| RawEntry {
        old_mode: mode::NONE,
        new_mode: mode::REGULAR,
        old_id: z.clone(),
        new_id: a.clone(),
        status: DiffStatus::Added,
        path: path.to_string(),
    };
    let bad = [
        format!("../x/{NAME}"),
        format!("p/../{NAME}"),
        format!("./{NAME}"),
        format!("p//{NAME}"),
        format!("/{NAME}"),
        "ops/2026-12/../../x.json".to_string(),
        format!("p\\..\\..\\q/{NAME}"),
        format!("C:/{NAME}"),
        format!("p/c:x/{NAME}"),
        // Every spelling of `.git` that git's `verify_path` refuses.
        format!(".git/{NAME}"),
        format!("p/.GIT/{NAME}"),
        format!("git~1/{NAME}"),
        format!(".git. /{NAME}"),
        format!(".git::$INDEX_ALLOCATION/{NAME}"),
        format!(".g\u{200c}it/{NAME}"),
    ];
    let good = [
        NAME.to_string(),
        format!("p/q/{NAME}"),
        format!(".hidden/{NAME}"),
        format!("ab:c/{NAME}"),
        format!(".github/{NAME}"),
        format!("x.git/{NAME}"),
    ];
    let mut entries: Vec<RawEntry> = bad.iter().chain(&good).map(|p| entry(p)).collect();
    // A non-op path is never materialized, so it is left to the engine as before.
    entries.push(entry("../README.md"));
    let c = Changes::classify(entries);
    let rejected: Vec<&str> = c.rejected.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(rejected, bad.iter().map(String::as_str).collect::<Vec<_>>());
    assert!(
        c.rejected
            .iter()
            .all(|r| r.reason == RejectReason::Unsupported)
    );
    let mut added: Vec<&str> = c.additions.iter().map(|x| x.path.as_str()).collect();
    added.sort_unstable();
    let mut want: Vec<&str> = good.iter().map(String::as_str).collect();
    want.sort_unstable();
    assert_eq!(added, want);
    assert_eq!(c.non_op.len(), 1);
}

fn refs_resolve_exactly(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let bare = env.bare_remote("g.git");
    let repo = Repo::open(&env.git, &bare, env.opts(&env.path("lock"), "m")).unwrap();
    let empty = repo.empty_tree().unwrap();
    let decoy = repo.commit_tree(&empty, &[], "decoy").unwrap();
    // A tag named like the data branch (any remote can create one, and a fetch of the code
    // repo brings it along) and a branch named like the tracking ref. `rev-parse --verify`
    // falls back to both when the real ref is missing.
    repo.set_ref("refs/tags/refs/heads/matyan-data", &decoy, "t")
        .unwrap();
    repo.set_ref("refs/heads/refs/remotes/origin/matyan-data", &decoy, "t")
        .unwrap();
    assert_eq!(repo.resolve_ref("refs/heads/matyan-data").unwrap(), None);
    assert!(!repo.ref_exists("refs/heads/matyan-data").unwrap());
    assert_eq!(
        repo.resolve_ref("refs/remotes/origin/matyan-data").unwrap(),
        None
    );
    let db = repo
        .ensure_data_branch(BRANCH, Some("origin"), "matyan: init")
        .unwrap();
    assert_eq!(db.source, BranchSource::Created);
    assert_ne!(db.tip, decoy);
    assert_eq!(
        repo.resolve_ref("refs/heads/matyan-data").unwrap(),
        Some(db.tip.clone())
    );
    assert_eq!(
        repo.resolve_ref("refs/tags/refs/heads/matyan-data")
            .unwrap(),
        Some(decoy)
    );
}

fn bare_clone_refuses_option_urls_and_runs_no_hook(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let remote = env.bare_remote("remote.git");
    env.code_repo("code", Some(&remote));
    let base = env.path("m");
    let dest = base.join("git");
    let marker = env.path("touched");

    let url = format!("--upload-pack=touch {}", sh_path(&marker));
    let err = env
        .git
        .clone_bare(&url, &dest, env.opts(&base, "m"))
        .unwrap_err();
    assert!(matches!(err, GitError::InvalidInput(_)), "{err}");
    assert!(!dest.exists());
    assert!(!marker.exists());

    // A hook in the hooks dir would run during the clone (`reference-transaction`).
    let hooks = base.join("no-hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("reference-transaction");
    std::fs::write(
        &hook,
        format!("#!/bin/sh\necho ran >> '{}'\n", sh_path(&marker)),
    )
    .unwrap();
    make_executable(&hook);
    let err = env
        .git
        .clone_bare(&s(&remote), &dest, env.opts(&base, "m"))
        .unwrap_err();
    assert!(matches!(err, GitError::InvalidInput(_)), "{err}");
    assert!(!marker.exists(), "a hook ran during the clone");
    assert!(!dest.exists());

    std::fs::remove_file(&hook).unwrap();
    let repo = env
        .git
        .clone_bare(&s(&remote), &dest, env.opts(&base, "m"))
        .unwrap();
    assert_eq!(repo.head_branch().unwrap().as_deref(), Some("main"));
    assert!(!marker.exists());
}

fn link_scan_ignores_log_show_signature(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let code = env.code_repo("code", None);
    env.set_global("log.showSignature", "true");
    // A commit with an SSH signature git cannot check: `log --show-signature` prints "No
    // signature" to stdout in front of its record.
    let tree = env.ok(&code, &["rev-parse", "HEAD^{tree}"]);
    let parent = env.ok(&code, &["rev-parse", "HEAD"]);
    let header = match format {
        ObjectFormat::Sha1 => "gpgsig",
        ObjectFormat::Sha256 => "gpgsig-sha256",
    };
    let raw = format!(
        "tree {tree}\nparent {parent}\nauthor A <a@example.invalid> 1766188800 +0000\n\
         committer A <a@example.invalid> 1766188800 +0000\n\
         {header} -----BEGIN SSH SIGNATURE-----\n U1NIU0lHAAAAAQ==\n -----END SSH SIGNATURE-----\n\
         \nsigned\n\nTicket: mt-7f3k9\n"
    );
    let file = env.path("commit.raw");
    std::fs::write(&file, raw).unwrap();
    let c = env.ok(&code, &["hash-object", "-t", "commit", "-w", &s(&file)]);
    let log = env
        .git
        .log_trailers(&code, "Ticket", &LogRevs::Revs(vec![c.clone()]))
        .unwrap();
    assert_eq!(log.len(), 2, "{log:?}");
    assert_eq!(log[0].commit.as_str(), c);
    assert_eq!(log[0].values, ["mt-7f3k9"]);
    assert_eq!(log[1].commit.as_str(), parent);
}

fn hash_files_runs_in_batches(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let bare = env.bare_remote("g.git");
    let trace = env.path("trace.log");
    let git = env.git_with(&[("GIT_TRACE", &s(&trace))]);
    let repo = Repo::open(&git, &bare, env.opts(&env.path("lock"), "m")).unwrap();
    let dir = env.path("files");
    std::fs::create_dir_all(&dir).unwrap();
    let body = |i: usize| format!("{{\"i\":{i}}}\n");
    let n = 1001;
    let paths: Vec<PathBuf> = (0..n)
        .map(|i| {
            let p = dir.join(format!("f{i}.json"));
            std::fs::write(&p, body(i)).unwrap();
            p
        })
        .collect();
    assert!(repo.hash_files(&[], true).unwrap().is_empty());
    let ids = repo.hash_files(&paths, true).unwrap();
    // At most 500 paths per process: 500 + 500 + 1.
    let calls = std::fs::read_to_string(&trace)
        .unwrap()
        .lines()
        .filter(|l| l.contains("built-in: git hash-object") && l.contains("--stdin-paths"))
        .count();
    assert_eq!(calls, 3);
    assert_eq!(ids.len(), n);
    for i in [0, 499, 500, 999, 1000] {
        assert_eq!(
            ids[i],
            repo.hash_bytes(body(i).as_bytes(), false).unwrap(),
            "{i}"
        );
        assert_eq!(repo.read_blob(&ids[i]).unwrap(), body(i).into_bytes());
    }
}

fn odd_default_branch_from_the_remote_is_refused(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let remote = env.bare_remote("remote.git");
    let code = env.code_repo("code", Some(&remote));
    env.ok(&remote, &["update-ref", "refs/heads/-x", "refs/heads/main"]);
    env.ok(&remote, &["symbolic-ref", "HEAD", "refs/heads/-x"]);
    let g = code.join(".git");
    let repo = Repo::open(&env.git, &g, env.opts(&g.join("matyan/state"), "m")).unwrap();
    let err = repo.remote_default_branch("origin").unwrap_err();
    assert!(matches!(err, GitError::Parse { .. }), "{err}");
    env.ok(&remote, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    assert_eq!(
        repo.remote_default_branch("origin").unwrap().as_deref(),
        Some("main")
    );
}

/// `Ops/` (or `OPS/`) is not `ops/`: format.md section 3 defines an op path by a segment
/// *equal to* `ops`, so the gate keeps such a file without reading it, like any non-op path.
/// What makes that safe on a case-insensitive file system (where `Ops/2026-12/x.json` would
/// land inside `ops/`) is that nothing hands it to the materializer: P-reconcile writes only
/// `Changes::additions`, and `doctor` restores only op paths (`compare_with_dir`).
fn case_variants_of_ops_are_never_materialized(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let bare = env.bare_remote("g.git");
    let lock = env.path("lock");
    let repo = Repo::open(&env.git, &bare, env.opts(&lock, "m")).unwrap();
    let h = repo
        .ensure_data_branch(BRANCH, None, "matyan: init")
        .unwrap()
        .tip;
    let variants = [
        "Ops/2026-12/20261220T000112004Z-0-5863fa6b85651ef0daf64a4be6c1df6e.json",
        "OPS/2026-12/x.json",
        "p/oPs/2026-12/x.json",
    ];
    for v in variants {
        assert!(!is_op_path(v), "{v}");
    }
    // Not even a change file: if it were ever read as data, the project would be blocked.
    let junk = repo.hash_bytes(b"not json\r\n", true).unwrap();
    let records: Vec<IndexRecord> = variants
        .iter()
        .map(|v| IndexRecord::file(*v, junk.clone()))
        .collect();
    // The remote's commit, on top of ours (no ref needed).
    let index = repo.scratch_index(lock.join("other.index"));
    index.reset(Some(&h)).unwrap();
    index.apply(&records).unwrap();
    let tree = index.write_tree().unwrap();
    let r = repo.commit_tree(&tree, &[&h], "case variants").unwrap();

    let inc = repo.inspect_incoming(&h, &r).unwrap();
    assert!(inc.is_clean(), "{:?}", inc.changes.rejected);
    assert!(inc.changes.additions.is_empty());
    let mut kept: Vec<&str> = inc.changes.non_op.iter().map(|e| e.path.as_str()).collect();
    kept.sort_unstable();
    let mut want = variants.to_vec();
    want.sort_unstable();
    assert_eq!(kept, want);
    let merged = repo
        .merge_incoming(&MergeRequest {
            branch: BRANCH,
            index_file: &lock.join("data.index"),
            incoming: &inc,
            apply_non_op: true,
            message: "matyan: merge",
        })
        .unwrap();
    assert_eq!(merged, MergeOutcome::FastForward { commit: r.clone() });

    // P-reconcile from the old tip: nothing to write.
    let c = repo.changes(Some(&h), &r).unwrap();
    assert!(c.is_clean());
    assert!(c.additions.is_empty(), "{:?}", c.additions);
    // From scratch (a fresh replica): only the root `.gitattributes`, a non-op path, too.
    let c = repo.changes(None, &r).unwrap();
    assert!(c.additions.is_empty(), "{:?}", c.additions);
    // `doctor` with an empty data dir: nothing is missing, so nothing is restored.
    let data = env.path("data");
    std::fs::create_dir_all(&data).unwrap();
    assert!(repo.compare_with_dir(&r, &data).unwrap().is_empty());
}

/// `update-index --index-info` replaces a directory with a file of the same name, so a
/// gate-clean non-op file `ops` from the remote would wipe out our `ops/` directory in the
/// union merge. The merge must refuse instead.
fn non_op_file_over_our_ops_dir_is_refused(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let remote = env.bare_remote("remote.git");
    let code_a = env.code_repo("code-a", Some(&remote));
    let code_b = env.clone(&remote, "code-b", &[]);
    // Two roots: unrelated histories, so the gate diffs from the empty tree.
    let a = Machine::branch_mode(&env, &code_a, "a");
    let b = Machine::branch_mode(&env, &code_b, "b");
    assert_eq!(source(&a), BranchSource::Created);
    assert_eq!(source(&b), BranchSource::Created);
    let ours = b.write_change("", "b1");
    b.commit_pending().unwrap();
    let before = b.tip().unwrap();

    // The remote's branch holds a file named `ops`: a non-op path, which the gate lets in.
    let blob = a.repo.hash_bytes(b"not a directory\n", true).unwrap();
    let parent = a.tip().unwrap();
    let out = a
        .repo
        .commit_records(&CommitRequest {
            branch: BRANCH,
            index_file: &a.index_file(),
            parent: Some(&parent),
            records: &[IndexRecord::file("ops", blob)],
            message: "a file named ops",
        })
        .unwrap();
    let CommitOutcome::Committed { commit } = out else {
        panic!("moved")
    };
    let pushed = a.repo.push_branch("origin", &commit, BRANCH).unwrap();
    assert!(matches!(pushed, PushOutcome::Pushed { .. }), "{pushed:?}");

    let r = match b.repo.fetch_branch("origin", BRANCH).unwrap() {
        FetchOutcome::Fetched { tip, .. } => tip,
        other => panic!("{other:?}"),
    };
    let inc = b.repo.inspect_incoming(&before, &r).unwrap();
    assert_eq!(inc.relation, Relation::Diverged);
    assert!(inc.is_clean(), "{:?}", inc.changes.rejected);

    let mut report = SyncReport::default();
    match b.fetch_and_merge(&mut report) {
        Err(SyncError::Git(GitError::InvalidInput(m))) => {
            assert!(m.contains("refusing to merge"), "{m}");
            assert!(m.contains(&ours), "{m}");
        }
        other => panic!("expected a refused merge, got {other:?}"),
    }
    assert_eq!(b.tip(), Some(before), "the branch did not move");
    assert!(b.tree_paths().contains(&ours), "our op file is still there");
}

/// The union must hold every op file of *both* sides: `update-index --index-info` skips a
/// path git refuses (exit 0, "Ignoring path"), so a merge built from a gated addition git
/// would not index would look, to every replica that has `R`, like a deletion of it. The
/// gate already refuses such paths; the merge checks again for a caller that skipped it.
fn union_that_would_lose_their_op_file_is_refused(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let bare = env.bare_remote("g.git");
    let lock = env.path("lock");
    let repo = Repo::open(&env.git, &bare, env.opts(&lock, "m")).unwrap();
    let root = repo
        .ensure_data_branch(BRANCH, None, "matyan: init")
        .unwrap()
        .tip;
    let body = repo.hash_bytes(b"{\"seed\":\"x\"}\n", true).unwrap();
    let attrs = repo.hash_bytes(ATTRIBUTES_CONTENT, true).unwrap();
    let out = repo
        .commit_records(&CommitRequest {
            branch: BRANCH,
            index_file: &lock.join("data.index"),
            parent: Some(&root),
            records: &[IndexRecord::file(change_path("", "ours"), body.clone())],
            message: "ours",
        })
        .unwrap();
    let CommitOutcome::Committed { commit: h } = out else {
        panic!("moved")
    };
    let name = change_path("", "theirs");
    let p = tree_with_file(&repo, &format!(".git/{name}"), &body);
    let tree = raw_tree(
        &repo,
        &[("100644", ".gitattributes", &attrs), ("40000", "p", &p)],
    );
    let r = repo.commit_tree(&tree, &[&root], "theirs").unwrap();
    let theirs_path = format!("p/.git/{name}");

    let inc = repo.inspect_incoming(&h, &r).unwrap();
    assert_eq!(inc.relation, Relation::Diverged);
    assert!(
        inc.changes.rejected.iter().any(|x| x.path == theirs_path),
        "the gate refuses it: {:?}",
        inc.changes.rejected
    );
    // A caller that merges it anyway.
    let forged = Incoming {
        changes: Changes {
            additions: vec![Addition {
                path: theirs_path.clone(),
                mode: mode::REGULAR,
                blob: body.clone(),
            }],
            rejected: Vec::new(),
            non_op: Vec::new(),
        },
        ..inc.clone()
    };
    let res = repo.merge_incoming(&MergeRequest {
        branch: BRANCH,
        index_file: &lock.join("data.index"),
        incoming: &forged,
        apply_non_op: true,
        message: "matyan: merge",
    });
    match res {
        Err(GitError::InvalidInput(m)) => {
            assert!(m.contains("their op files"), "{m}");
            assert!(m.contains(&theirs_path), "{m}");
        }
        other => panic!("expected a refused merge, got {other:?}"),
    }
    assert_eq!(repo.resolve_ref("refs/heads/matyan-data").unwrap(), Some(h));
}

/// `doctor` (`compare_with_dir`) on a branch changed outside Matyan never looks outside the
/// data dir: an op path with a `..` segment is skipped, so nothing is restored there.
fn doctor_comparison_stays_inside_the_data_dir(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let bare = env.bare_remote("g.git");
    let repo = Repo::open(&env.git, &bare, env.opts(&env.path("lock"), "m")).unwrap();
    let blob = repo.hash_bytes(b"{\"v\":1}\n", true).unwrap();
    let data = env.path("d").join("data");
    std::fs::create_dir_all(&data).unwrap();
    let outside = tree_with_file(&repo, &format!("../outside/{NAME}"), &blob);
    assert_eq!(repo.compare_with_dir(&outside, &data).unwrap(), []);
    assert!(!env.path("d").join("outside").exists());
    // A safe op path is still reported.
    let inside = tree_with_file(&repo, NAME, &blob);
    assert_eq!(
        repo.compare_with_dir(&inside, &data).unwrap(),
        [(NAME.to_string(), DirMismatch::Missing)]
    );
}

both_formats!(
    incoming_op_paths_that_leave_the_data_dir_are_rejected,
    union_that_would_lose_their_op_file_is_refused,
    doctor_comparison_stays_inside_the_data_dir,
    case_variants_of_ops_are_never_materialized,
    non_op_file_over_our_ops_dir_is_refused,
    refs_resolve_exactly,
    bare_clone_refuses_option_urls_and_runs_no_hook,
    link_scan_ignores_log_show_signature,
    hash_files_runs_in_batches,
    odd_default_branch_from_the_remote_is_refused,
);
