//! `Engine::link_scan` (cli.md section 6.23, T-0067): `Ticket:` trailers in code commits
//! become `commit:<sha>` links, once; scans are incremental per work tree; the data branch is
//! never scanned.

mod common;

use std::path::Path;

use common::{Fixture, git};
use matyan_engine::*;

fn commit(dir: &Path, file: &str, msg: &str) -> String {
    std::fs::write(dir.join(file), msg).unwrap();
    git(dir, &["add", file]);
    git(dir, &["commit", "-q", "-m", msg]);
    git(dir, &["rev-parse", "HEAD"]).trim().to_string()
}

fn create(e: &mut Engine, title: &str) -> String {
    e.create(&CreateRequest {
        title: title.into(),
        ..Default::default()
    })
    .unwrap()
    .ticket
    .id
}

fn scan(e: &mut Engine) -> LinkScanResult {
    e.link_scan(&LinkScanRequest::default()).unwrap()
}

fn commit_links(e: &mut Engine, id: &str) -> Vec<String> {
    e.ticket(id)
        .unwrap()
        .ticket
        .links
        .into_iter()
        .filter(|l| l.starts_with("commit:"))
        .collect()
}

#[test]
fn trailers_link_commits_once() {
    let f = Fixture::branch_mode();
    let mut e = f.human();
    let a = create(&mut e, "A");
    let b = create(&mut e, "B");
    let c = create(&mut e, "C, imported as T-0003");
    e.update(&UpdateRequest {
        id: c.clone(),
        links: vec![SetEdit::Add("alias:T-0003".into())],
        ..Default::default()
    })
    .unwrap();
    let gone = create(&mut e, "Deleted");
    e.update(&UpdateRequest {
        id: gone.clone(),
        deleted: Some(true),
        ..Default::default()
    })
    .unwrap();
    let suffix = b.split_once('-').unwrap().1.to_string();
    let c1 = commit(
        &f.root,
        "one.txt",
        &format!(
            "Several tickets\n\nBody.\n\nTicket: {a}\nticket: {suffix}, T-0003\nTicket: {gone} mt-zzzzz xx-abcde\n"
        ),
    );
    let c2 = commit(
        &f.root,
        "two.txt",
        &format!(
            "Body only\n\nTicket: {a} is mentioned in the body,\nnot in a trailer block.\n\nEnd.\n"
        ),
    );
    let c3 = commit(
        &f.root,
        "three.txt",
        &format!("Folded\n\nTicket: {a}\n  {c}\n"),
    );
    let before = f.change_files().len();
    let r = scan(&mut e);
    assert_eq!(r.scanned, 3);
    assert_eq!(r.range, "HEAD");
    // c1: a, b (by its suffix), c (alias), gone, mt-zzzzz, xx-abcde; c3: a, c.
    assert_eq!(r.trailers, 8);
    let mut linked: Vec<(String, String)> = r
        .linked
        .iter()
        .map(|l| (l.ticket.clone(), l.commit.clone()))
        .collect();
    linked.sort();
    let mut want = vec![
        (a.clone(), c1.clone()),
        (b.clone(), c1.clone()),
        (c.clone(), c1.clone()),
        (a.clone(), c3.clone()),
        (c.clone(), c3.clone()),
    ];
    want.sort();
    assert_eq!(linked, want);
    assert_eq!(r.tickets, 3);
    assert_eq!(r.writes.len(), 1, "one change");
    assert_eq!(f.change_files().len(), before + 1);
    assert_eq!(r.writes[0].items, ["links +5 commits"]);
    let unknown: Vec<(&str, &str)> = r
        .unknown
        .iter()
        .map(|u| (u.value.as_str(), u.reason.as_str()))
        .collect();
    assert_eq!(
        unknown,
        [
            (gone.as_str(), "deleted"),
            ("mt-zzzzz", "unknown ticket"),
            ("xx-abcde", "unknown ticket")
        ]
    );
    let warnings = e.take_warnings();
    assert!(
        warnings.iter().any(|w| w.kind == "unknown_ticket"
            && w.message == format!("unknown ticket mt-zzzzz in commit {}", &c1[..7])),
        "{warnings:?}"
    );
    assert!(!commit_links(&mut e, &a).contains(&format!("commit:{c2}")));
    assert_eq!(commit_links(&mut e, &a).len(), 2);
    assert_eq!(commit_links(&mut e, &b), [format!("commit:{c1}")]);
    assert_eq!(commit_links(&mut e, &c).len(), 2);

    // A second scan reads nothing new; --all rereads everything and links nothing again.
    let before = f.change_files().len();
    let r = scan(&mut e);
    assert_eq!(r.scanned, 0);
    assert!(r.range.ends_with("..HEAD"), "{}", r.range);
    let r = e
        .link_scan(&LinkScanRequest {
            all: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.scanned, 3);
    assert!(r.linked.is_empty());
    assert_eq!(r.already_linked, 5);
    assert!(r.writes.is_empty());
    assert_eq!(f.change_files().len(), before);

    // A new commit: only it is read.
    let c4 = commit(&f.root, "four.txt", &format!("Four\n\nTicket: {b}\n"));
    let r = scan(&mut e);
    assert_eq!(r.scanned, 1);
    assert_eq!(r.linked.len(), 1);
    assert_eq!(r.linked[0].commit, c4);
    assert_eq!(r.writes[0].ticket.as_deref(), Some(b.as_str()));
}

#[test]
fn ranges_dry_runs_and_the_data_branch() {
    let f = Fixture::branch_mode();
    let mut e = f.human();
    let a = create(&mut e, "A");
    let c1 = commit(&f.root, "one.txt", &format!("One\n\nTicket: {a}\n"));
    let c2 = commit(&f.root, "two.txt", &format!("Two\n\nTicket: {a}\n"));
    // A dry run writes and remembers nothing.
    let before = f.change_files().len();
    let r = e
        .link_scan(&LinkScanRequest {
            dry_run: true,
            ..Default::default()
        })
        .unwrap();
    assert!(r.dry_run);
    assert_eq!(r.linked.len(), 2);
    assert!(r.writes.is_empty());
    assert_eq!(f.change_files().len(), before);
    // A range.
    let r = e
        .link_scan(&LinkScanRequest {
            rev: Some(format!("{c1}..{c2}")),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.scanned, 1);
    assert_eq!(commit_links(&mut e, &a), [format!("commit:{c2}")]);
    // --rev doesn't move the remembered commit: the next plain scan reads all of HEAD.
    let r = scan(&mut e);
    assert_eq!(r.range, "HEAD");
    assert_eq!(r.scanned, 2);
    assert_eq!(r.linked.len(), 1);
    assert_eq!(r.linked[0].commit, c1);
    // --rev and --all together, and an option smuggled in as a range, are refused.
    let err = e
        .link_scan(&LinkScanRequest {
            rev: Some("HEAD".into()),
            all: true,
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Arg);
    let err = e
        .link_scan(&LinkScanRequest {
            rev: Some("--output=/tmp/x".into()),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Arg);

    // A commit on the data branch with a trailer (made by hand, with the same tree) is never
    // scanned, even with --all.
    let tip = git(&f.root, &["rev-parse", "refs/heads/matyan-data"]);
    let tree = git(&f.root, &["rev-parse", "refs/heads/matyan-data^{tree}"]);
    let data_commit = git(
        &f.root,
        &[
            "commit-tree",
            tree.trim(),
            "-p",
            tip.trim(),
            "-m",
            &format!("matyan: data\n\nTicket: {a}"),
        ],
    );
    git(
        &f.root,
        &[
            "update-ref",
            "refs/heads/matyan-data",
            data_commit.trim(),
            tip.trim(),
        ],
    );
    let r = e
        .link_scan(&LinkScanRequest {
            all: true,
            ..Default::default()
        })
        .unwrap();
    assert!(r.linked.is_empty(), "{r:?}");
    assert!(
        !commit_links(&mut e, &a).contains(&format!("commit:{}", data_commit.trim())),
        "the data branch was scanned"
    );
}

#[test]
fn each_work_tree_keeps_its_own_place_and_other_repos_can_be_given() {
    let f = Fixture::branch_mode();
    let mut e = f.human();
    let a = create(&mut e, "A");
    commit(&f.root, "one.txt", &format!("One\n\nTicket: {a}\n"));
    assert_eq!(scan(&mut e).linked.len(), 1);
    // A linked worktree on another branch.
    let wt = f.root.parent().unwrap().join("wt");
    git(
        &f.root,
        &["worktree", "add", "-q", "-b", "side", wt.to_str().unwrap()],
    );
    let side = commit(&wt, "side.txt", &format!("Side\n\nTicket: {a}\n"));
    let r = e
        .link_scan(&LinkScanRequest {
            repo: Some(wt.clone()),
            ..Default::default()
        })
        .unwrap();
    // Its first scan reads its whole HEAD (2 commits); one is new.
    assert_eq!(r.scanned, 2);
    assert_eq!(r.linked.len(), 1);
    assert_eq!(r.linked[0].commit, side);
    let r = e
        .link_scan(&LinkScanRequest {
            repo: Some(wt),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.scanned, 0);
    // The main work tree's place is unchanged.
    assert_eq!(scan(&mut e).scanned, 0);

    // A dir-mode project outside any git repo needs --repo.
    let g = Fixture::dir_mode();
    let mut d = g.human();
    let err = d.link_scan(&LinkScanRequest::default()).unwrap_err();
    assert_eq!(err.code, ErrorCode::Arg);
    assert!(
        err.message.contains("give the code repo with --repo"),
        "{}",
        err.message
    );
    let x = create(&mut d, "X");
    let r = d
        .link_scan(&LinkScanRequest {
            repo: Some(f.root.clone()),
            all: true,
            ..Default::default()
        })
        .unwrap();
    // The trailers name tickets of the other project: unknown here.
    assert!(r.linked.is_empty());
    assert_eq!(r.unknown.len(), 2);
    let _ = x;
}
