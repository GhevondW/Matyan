//! `Git::log_trailers` and its helpers (cli.md section 6.23): git's own trailer parsing, in
//! one process, for a work tree's `HEAD`, a range, or every ref but the data branch.

mod common;

use common::{TestEnv, s};
use matyan_git::{LogRevs, ObjectFormat, TrailerCommit};

fn commit(env: &TestEnv, dir: &std::path::Path, file: &str, msg: &str) -> String {
    std::fs::write(dir.join(file), msg).unwrap();
    env.ok(dir, &["add", file]);
    env.ok(dir, &["commit", "-q", "-m", msg]);
    env.ok(dir, &["rev-parse", "HEAD"])
}

fn values<'a>(log: &'a [TrailerCommit], sha: &str) -> &'a [String] {
    &log.iter()
        .find(|c| c.commit.as_str() == sha)
        .unwrap_or_else(|| panic!("{sha} not in the log"))
        .values
}

fn trailers(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let dir = env.code_repo("code", None);
    let git = env.git_with(&[]);
    let two = commit(
        &env,
        &dir,
        "a.txt",
        "Two tickets\n\nBody text.\n\nTicket: mt-7f3k9\nticket: T-0003, mt-2b8xq\nSigned-off-by: t <t@example.invalid>\n",
    );
    let body_only = commit(
        &env,
        &dir,
        "b.txt",
        "Mentions a ticket in the body\n\nTicket: mt-zzzzz is mentioned here\nbut this paragraph is not a trailer block.\n\nMore text at the end.\n",
    );
    let folded = commit(
        &env,
        &dir,
        "c.txt",
        "Folded\n\nTicket: mt-aaaa1\n  mt-bbbb2\n",
    );
    let log = git
        .log_trailers(&dir, "Ticket", &LogRevs::Revs(vec!["HEAD".into()]))
        .unwrap();
    assert_eq!(log.len(), 4, "{log:?}");
    // Newest first, as git log lists them.
    assert_eq!(log[0].commit.as_str(), folded);
    assert_eq!(log[0].commit.as_str().len(), format.hex_len());
    assert_eq!(values(&log, &two), ["mt-7f3k9", "T-0003, mt-2b8xq"]);
    assert!(values(&log, &body_only).is_empty());
    assert_eq!(values(&log, &folded), ["mt-aaaa1 mt-bbbb2"]);

    // A range.
    let range = format!("{two}..HEAD");
    let log = git
        .log_trailers(&dir, "Ticket", &LogRevs::Revs(vec![range]))
        .unwrap();
    assert_eq!(log.len(), 2);
    // Options can't be smuggled in as revisions.
    assert!(
        git.log_trailers(&dir, "Ticket", &LogRevs::Revs(vec!["--all".into()]))
            .is_err()
    );
    assert!(
        git.log_trailers(&dir, "Tic,ket", &LogRevs::Revs(vec!["HEAD".into()]))
            .is_err()
    );

    // HEAD, ancestry.
    let head = git.resolve_commit(&dir, "HEAD").unwrap().unwrap();
    assert_eq!(head.as_str(), folded);
    let two_id = git.resolve_commit(&dir, &two).unwrap().unwrap();
    assert!(git.is_ancestor_in(&dir, &two_id, &head).unwrap());
    assert!(!git.is_ancestor_in(&dir, &head, &two_id).unwrap());
    assert!(
        git.resolve_commit(&dir, "no-such-branch")
            .unwrap()
            .is_none()
    );
}

fn every_ref_but_the_data_branch(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let dir = env.code_repo("code", None);
    let git = env.git_with(&[]);
    env.ok(&dir, &["checkout", "-q", "-b", "feature"]);
    let on_feature = commit(&env, &dir, "f.txt", "Feature\n\nTicket: mt-feat1\n");
    env.ok(&dir, &["checkout", "-q", "main"]);
    // An orphan data branch whose commit carries a trailer: it must never be scanned.
    env.ok(&dir, &["checkout", "-q", "--orphan", "matyan-data"]);
    let on_data = commit(&env, &dir, "d.txt", "matyan: data\n\nTicket: mt-data1\n");
    env.ok(&dir, &["checkout", "-q", "-f", "main"]);

    let log = git
        .log_trailers(&dir, "Ticket", &LogRevs::Revs(vec!["HEAD".into()]))
        .unwrap();
    assert_eq!(log.len(), 1, "only main's commit: {log:?}");
    let log = git
        .log_trailers(
            &dir,
            "Ticket",
            &LogRevs::AllExcept(vec![
                "refs/heads/matyan-data".into(),
                "refs/remotes/*/matyan-data".into(),
            ]),
        )
        .unwrap();
    assert!(log.iter().any(|c| c.commit.as_str() == on_feature));
    assert!(!log.iter().any(|c| c.commit.as_str() == on_data), "{log:?}");
    assert!(
        git.log_trailers(
            &dir,
            "Ticket",
            &LogRevs::AllExcept(vec!["matyan-data".into()])
        )
        .is_err()
    );
}

fn a_linked_worktree_has_its_own_head(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let dir = env.code_repo("code", None);
    let git = env.git_with(&[]);
    let wt = env.root.join("wt");
    env.ok(&dir, &["worktree", "add", "-q", "-b", "side", &s(&wt)]);
    let side = commit(&env, &wt, "w.txt", "Side\n\nTicket: mt-side1\n");
    let log = git
        .log_trailers(&wt, "Ticket", &LogRevs::Revs(vec!["HEAD".into()]))
        .unwrap();
    assert_eq!(log[0].commit.as_str(), side);
    assert_eq!(log[0].values, ["mt-side1"]);
    let main = git
        .log_trailers(&dir, "Ticket", &LogRevs::Revs(vec!["HEAD".into()]))
        .unwrap();
    assert_eq!(main.len(), 1);
}

#[test]
fn an_unborn_head_resolves_to_nothing() {
    let env = TestEnv::new(ObjectFormat::Sha1);
    let dir = env.root.join("empty");
    env.ok(&env.root, &["init", "-q", &s(&dir)]);
    let git = env.git_with(&[]);
    assert!(git.resolve_commit(&dir, "HEAD").unwrap().is_none());
    let log = git
        .log_trailers(
            &dir,
            "Ticket",
            &LogRevs::AllExcept(vec!["refs/heads/matyan-data".into()]),
        )
        .unwrap();
    assert!(log.is_empty());
    let outside = env.root.join("not-a-repo");
    std::fs::create_dir_all(&outside).unwrap();
    assert!(matches!(
        git.resolve_commit(&outside, "HEAD"),
        Err(matyan_git::GitError::NotARepository { .. })
    ));
}

both_formats!(
    trailers,
    every_ref_but_the_data_branch,
    a_linked_worktree_has_its_own_head
);
