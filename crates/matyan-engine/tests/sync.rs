//! Sync between machines through a local bare remote (runtime.md section 10): exchange in branch
//! mode for both object formats, unrelated histories, the validity gate (modified, invalid,
//! unknown-version and non-op incoming files), a rejected push that is retried, a rewritten
//! remote, crashes between steps, status and doctor.

#[path = "common/machines.rs"]
mod machines;

use std::collections::BTreeMap;

use machines::{BRANCH, Machine, World, assert_converged};
use matyan_core::validate::encode_valid;
use matyan_core::{Actor, ActorKind, Change, Hlc, Op, ReplicaId, TicketId};
use matyan_engine::*;
use serde_json::json;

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

/// A worktree of the remote's data branch, to change the remote behind Matyan's back.
fn tamper_clone(w: &World, name: &str) -> std::path::PathBuf {
    let dir = w.root.join(name);
    w.git(
        &w.root,
        &[
            "clone",
            "-q",
            "-b",
            BRANCH,
            w.code_remote.to_str().unwrap(),
            dir.to_str().unwrap(),
        ],
    );
    dir
}

fn commit_push(w: &World, dir: &std::path::Path, msg: &str) {
    w.git(dir, &["add", "-A"]);
    w.git(dir, &["commit", "-q", "-m", msg]);
    w.git(dir, &["push", "-q", "origin", BRANCH]);
}

fn exchange(format: &'static str) {
    let w = World::new(format);
    let ms = w.branch_machines(&["a", "b"]);
    let (a, b) = (&ms[0], &ms[1]);
    let head_before = w.git(&b.code, &["rev-parse", "HEAD"]);
    let status_before = w.git(&b.code, &["status", "--porcelain"]);
    let index_before = std::fs::read(b.code.join(".git").join("index")).unwrap();

    create(&mut a.human(), "From A");
    // B opened before A's first sync, so it created its own empty data branch.
    create(&mut b.human(), "From B");

    let ra = a.sync().unwrap();
    assert_eq!(ra.status, SyncStatus::Ok);
    assert_eq!(ra.committed, 1);
    assert_eq!(ra.pushed, 1);
    assert_eq!(ra.push.as_deref(), Some("created"));

    // Unrelated histories: B merges A's branch, which shares no commit with its own.
    let rb = b.sync().unwrap();
    assert_eq!(rb.status, SyncStatus::Ok, "{rb:?}");
    assert_eq!(rb.committed, 1);
    assert_eq!(rb.received, 1);
    assert_eq!(rb.received_tickets.len(), 1);
    assert_eq!(rb.pushed, 1);

    let ra2 = a.sync().unwrap();
    assert_eq!(ra2.received, 1);
    assert_eq!(ra2.pushed, 0);
    assert_eq!(titles(a), vec!["From A", "From B"]);
    assert_eq!(titles(b), vec!["From A", "From B"]);
    assert_converged(&ms);
    assert_eq!(a.tip(&w, BRANCH), b.tip(&w, BRANCH));

    // The code branch, the user's index and the work tree never changed.
    assert_eq!(w.git(&b.code, &["rev-parse", "HEAD"]), head_before);
    assert_eq!(w.git(&b.code, &["status", "--porcelain"]), status_before);
    assert_eq!(
        std::fs::read(b.code.join(".git").join("index")).unwrap(),
        index_before
    );
    let branches = w.git(&b.code, &["branch", "--show-current"]);
    assert_eq!(branches.trim(), "main");

    // Status after everything: nothing pending, nothing ahead or behind.
    let st = b.human().status().unwrap();
    assert_eq!(st.pending, 0);
    assert_eq!(st.unpushed, 0);
    assert_eq!(st.ahead, Some(0));
    assert_eq!(st.behind, Some(0));
    assert_eq!(st.incoming, Some(0));
    assert!(st.last_fetch.is_some());
    assert!(!st.sync.stale);
}

#[test]
fn exchange_sha1() {
    exchange("sha1");
}

#[test]
fn exchange_sha256() {
    exchange("sha256");
}

#[test]
fn status_counts_before_and_after_commit_fetch_and_push() {
    let w = World::new("sha1");
    let ms = w.branch_machines(&["a", "b"]);
    let (a, b) = (&ms[0], &ms[1]);
    a.sync().unwrap();
    b.sync().unwrap();
    a.sync().unwrap();

    create(&mut a.human(), "One");
    create(&mut a.human(), "Two");
    let s = a.human().sync_state().unwrap();
    assert_eq!((s.pending, s.unpushed), (2, 0));
    assert_eq!((s.ahead, s.behind), (Some(0), Some(0)));

    // Commit without pushing.
    let r = a
        .sync_with(&SyncOptions {
            push: false,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.committed, 2);
    assert!(r.push.is_none());
    let s = a.human().sync_state().unwrap();
    assert_eq!((s.pending, s.unpushed), (0, 2));
    assert_eq!((s.ahead, s.behind), (Some(1), Some(0)));

    a.sync().unwrap();
    let s = a.human().sync_state().unwrap();
    assert_eq!((s.pending, s.unpushed, s.ahead), (0, 0, Some(0)));

    // B fetches without merging nothing yet: after its fetch-only view, incoming shows.
    let s = b.human().sync_state().unwrap();
    assert_eq!(s.incoming, Some(0), "as of B's last fetch");
    b.sync_with(&SyncOptions {
        push: false,
        ..Default::default()
    })
    .unwrap();
    let s = b.human().sync_state().unwrap();
    assert_eq!((s.incoming, s.behind), (Some(0), Some(0)));
    assert_eq!(titles(b), vec!["One", "Two"]);
}

#[test]
fn no_remote_commits_only_and_dir_mode_has_no_sync() {
    let w = World::new("sha1");
    let code = w.root.join("solo");
    w.git(&w.root, &["init", "-q", code.to_str().unwrap()]);
    let m = w.machine_at("solo", code);
    m.init("branch:matyan-data");
    create(&mut m.human(), "Alone");
    let r = m.sync().unwrap();
    assert_eq!(r.status, SyncStatus::CommittedOnly);
    assert_eq!(r.committed, 1);
    assert!(
        r.compact_text(&compact::View::new("x", 0))
            .contains("no remote configured")
    );
    assert_eq!(m.human().sync_state().unwrap().pending, 0);

    let dir = w.root.join("plain");
    std::fs::create_dir_all(&dir).unwrap();
    let d = w.machine_at("plain", dir);
    d.init("dir:.matyan-data");
    create(&mut d.human(), "Plain");
    let r = d.sync().unwrap();
    assert_eq!(r.mode, "dir");
    assert_eq!(
        r.compact_text(&compact::View::new("x", 0)),
        "sync: not available for dir: data; nothing to do"
    );
    assert_eq!(r.human_text(), "sync: not available for dir: data\n");
}

/// Two machines that already exchanged one ticket.
fn synced_pair(w: &World) -> (Vec<Machine>, String) {
    let ms = w.branch_machines(&["a", "b"]);
    let id = create(&mut ms[0].human(), "Shared");
    ms[0].sync().unwrap();
    ms[1].sync().unwrap();
    ms[0].sync().unwrap();
    (ms, id)
}

#[test]
fn an_incoming_modified_op_file_is_refused_and_nothing_is_merged() {
    let w = World::new("sha1");
    let (ms, _) = synced_pair(&w);
    let (a, b) = (&ms[0], &ms[1]);
    // Someone edits a change file on the remote and adds a valid change in the same push.
    create(&mut a.human(), "Valid but in a bad push");
    a.sync().unwrap();
    let t = tamper_clone(&w, "tamper");
    // The oldest change file, which B already has.
    let ops = t.join("ops");
    let month = std::fs::read_dir(&ops)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut names: Vec<_> = std::fs::read_dir(&month)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    names.sort();
    let file = names[0].clone();
    let mut bytes = std::fs::read(&file).unwrap();
    bytes.insert(1, b' ');
    std::fs::write(&file, bytes).unwrap();
    commit_push(&w, &t, "edit a change file");

    let files_before = b.data_files();
    let dumps_before = b.dumps();
    let tip_before = b.tip(&w, BRANCH);
    let err = b.sync().unwrap_err();
    assert_eq!(err.code, ErrorCode::RemoteInvalid, "{err}");
    let report = err.sync.as_ref().expect("the report");
    assert_eq!(report.status, SyncStatus::Rejected);
    assert!(
        report.rejected.iter().any(|r| r.reason == "modified"),
        "{:?}",
        report.rejected
    );
    // Nothing merged: the valid addition in the same push did not arrive either.
    assert_eq!(b.data_files(), files_before);
    assert_eq!(b.dumps(), dumps_before);
    assert_eq!(b.tip(&w, BRANCH), tip_before);
    assert_eq!(titles(b), vec!["Shared"]);

    // The refusal is visible: status, the sync_refused notice, doctor's incoming check.
    let mut e = b.human();
    let s = e.sync_state().unwrap();
    assert!(s.refused.is_some());
    assert!(s.notices().iter().any(|n| n.kind == "sync_refused"));
    let d = e.doctor(DoctorOptions::default()).unwrap();
    let inc = d.checks.iter().find(|c| c.name == "incoming").unwrap();
    assert_eq!(inc.level, Level::Fail);
    assert!(inc.details.iter().any(|x| x.contains("modified")));
    assert_eq!(d.exit_code(), 6);
    // Local work goes on.
    create(&mut e, "Still works locally");

    // Fix the remote with a normal commit; the gate judges the net diff.
    w.git(&t, &["revert", "--no-edit", "HEAD"]);
    w.git(&t, &["push", "-q", "origin", BRANCH]);
    let r = b.sync().unwrap();
    assert_eq!(r.status, SyncStatus::Ok);
    assert!(b.human().sync_state().unwrap().refused.is_none());
    assert_eq!(
        titles(b),
        vec!["Shared", "Still works locally", "Valid but in a bad push"]
    );
    a.sync().unwrap();
    assert_converged(&ms);
}

#[test]
fn incoming_invalid_and_unknown_version_changes_are_refused() {
    let w = World::new("sha1");
    let (ms, id) = synced_pair(&w);
    let b = &ms[1];
    let t = tamper_clone(&w, "tamper");
    let month = t.join("ops").join("2026-12");
    std::fs::create_dir_all(&month).unwrap();
    // A file that is not a change, an invalid change, and a change of format version 2.
    std::fs::write(t.join("ops").join("README"), "not a change\n").unwrap();
    std::fs::write(
        month.join("20261220T000112004Z-0-0123456789abcdef0123456789abcdef.json"),
        "{\"v\":1}\n",
    )
    .unwrap();
    let change = Change {
        v: 2,
        hlc: Hlc::new(w.base_ms, 0),
        replica: ReplicaId::parse("zz0ther0rep").unwrap(),
        actor: Actor {
            kind: ActorKind::Human,
            name: "eve".into(),
            machine: "far".into(),
            model: None,
            session: None,
            extra: BTreeMap::new(),
        },
        seen: BTreeMap::new(),
        ops: vec![Op::Set {
            ticket: TicketId::parse(&id).unwrap(),
            field: "priority".into(),
            value: json!(0),
        }],
        extra: BTreeMap::new(),
    };
    let enc = change.encode().unwrap();
    let rel = matyan_core::layout::relative_path(change.hlc, &enc.id);
    let p = t.join(&rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, &enc.bytes).unwrap();
    commit_push(&w, &t, "bad files");

    let before = b.dumps();
    let err = b.sync().unwrap_err();
    assert_eq!(err.code, ErrorCode::RemoteInvalid);
    assert!(err.message.contains("upgrade Matyan"), "{}", err.message);
    let r = err.sync.unwrap();
    let reasons: Vec<&str> = r.rejected.iter().map(|x| x.reason.as_str()).collect();
    assert!(reasons.contains(&"bad_path"), "{reasons:?}");
    assert!(reasons.contains(&"unsupported_version"), "{reasons:?}");
    assert_eq!(r.rejected.len(), 3, "{:?}", r.rejected);
    assert_eq!(b.dumps(), before);
    // The local project stays open.
    assert_eq!(titles(b), vec!["Shared"]);
}

#[test]
fn a_readme_on_the_remote_is_kept_and_never_read() {
    let w = World::new("sha1");
    let (ms, _) = synced_pair(&w);
    let (a, b) = (&ms[0], &ms[1]);
    let t = tamper_clone(&w, "readme");
    std::fs::write(t.join("README.md"), "# Our tickets\n").unwrap();
    commit_push(&w, &t, "add a README");

    create(&mut b.human(), "After the README");
    let r = b.sync().unwrap();
    assert_eq!(r.status, SyncStatus::Ok);
    let ignored = r
        .warnings
        .iter()
        .find(|x| x.kind == "ignored_paths")
        .unwrap();
    assert_eq!(ignored.paths, vec!["README.md".to_string()]);
    // Kept in the branch (B's merge was pushed and still has it), never materialized.
    let tree = w.git(&b.git_dir(), &["ls-tree", "--name-only", BRANCH]);
    assert!(tree.lines().any(|l| l == "README.md"), "{tree}");
    assert!(!b.human().locations().data_dir.join("README.md").exists());
    let remote_tree = w.git(&w.code_remote, &["ls-tree", "--name-only", BRANCH]);
    assert!(remote_tree.lines().any(|l| l == "README.md"));
    a.sync().unwrap();
    assert_converged(&ms);
}

/// A git wrapper that, on the first `push`, first pushes `<other git dir>`'s data branch, so
/// the engine's own push is rejected as behind.
#[cfg(unix)]
fn racing_git(w: &World, other_git_dir: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let marker = w.root.join("race-once");
    std::fs::write(&marker, "").unwrap();
    let script = w.root.join("racing-git.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n\
             for a in \"$@\"; do\n\
               if [ \"$a\" = push ] && [ -f '{marker}' ]; then\n\
                 rm -f '{marker}'\n\
                 git --git-dir='{other}' push -q '{remote}' refs/heads/{BRANCH}:refs/heads/{BRANCH} >/dev/null 2>&1\n\
               fi\n\
             done\n\
             exec git \"$@\"\n",
            marker = marker.display(),
            other = other_git_dir.display(),
            remote = w.code_remote.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

#[cfg(unix)]
#[test]
fn a_rejected_push_is_retried_and_succeeds() {
    let w = World::new("sha1");
    let (ms, _) = synced_pair(&w);
    let (a, b) = (&ms[0], &ms[1]);
    // B commits a change locally (no push); the wrapper pushes it in the middle of A's sync.
    create(&mut b.human(), "B, pushed during A's sync");
    b.sync_with(&SyncOptions {
        push: false,
        ..Default::default()
    })
    .unwrap();
    create(&mut a.human(), "A");
    let mut o = a.options(None);
    o.git_exe = racing_git(&w, &b.git_dir());
    let r = Engine::open(o)
        .unwrap()
        .sync(&SyncOptions::default())
        .unwrap();
    assert_eq!(r.status, SyncStatus::Ok);
    assert_eq!(r.attempts, 2, "{r:?}");
    assert_eq!(r.received, 1);
    assert_eq!(r.pushed, 1);
    b.sync().unwrap();
    assert_converged(&ms);
    assert_eq!(titles(a), vec!["A", "B, pushed during A's sync", "Shared"]);
}

#[test]
fn a_rewritten_remote_warns_and_loses_nothing() {
    let w = World::new("sha1");
    let (ms, _) = synced_pair(&w);
    let (a, b) = (&ms[0], &ms[1]);
    let old = w
        .git(&w.code_remote, &["rev-parse", BRANCH])
        .trim()
        .to_string();
    create(&mut b.human(), "Dropped by the force-push");
    b.sync().unwrap();
    a.sync().unwrap();
    // Someone force-pushes the remote back.
    w.git(
        &w.code_remote,
        &["update-ref", &format!("refs/heads/{BRANCH}"), &old],
    );
    create(&mut a.human(), "After the rewrite");
    let r = a.sync().unwrap();
    assert!(
        r.warnings.iter().any(|x| x.kind == "remote_rewritten"),
        "{r:?}"
    );
    assert_eq!(r.pushed, 2);
    b.sync().unwrap();
    assert_converged(&ms);
    assert_eq!(
        titles(b),
        vec!["After the rewrite", "Dropped by the force-push", "Shared"]
    );
}

#[test]
fn a_crash_between_steps_is_finished_by_the_next_sync() {
    let w = World::new("sha1");
    let (ms, _) = synced_pair(&w);
    let (a, b) = (&ms[0], &ms[1]);

    // P-commit moved the branch, then the process died.
    create(&mut a.human(), "Committed before the crash");
    let err = a
        .sync_with(&SyncOptions {
            crash_at: Some(CrashPoint::AfterCommitRef),
            ..Default::default()
        })
        .unwrap_err();
    assert!(err.message.contains("simulated crash"));
    let lock_dir = a.code.join(".git").join("matyan").join("state");
    let materialized = std::fs::read_to_string(lock_dir.join("materialized")).unwrap();
    let tip = w.git(&a.code, &["rev-parse", BRANCH]);
    assert_ne!(materialized.trim(), tip.trim(), "materialized lags the tip");
    // The next open finishes P-reconcile and the flags (runtime.md section 16).
    assert_eq!(a.human().sync_state().unwrap().pending, 0);
    let r = a.sync().unwrap();
    assert_eq!(r.committed, 0, "already committed");
    assert_eq!(r.pushed, 1);
    assert_eq!(a.human().sync_state().unwrap().pending, 0);

    // After the commit, before the push.
    create(&mut a.human(), "Pushed after the crash");
    a.sync_with(&SyncOptions {
        crash_at: Some(CrashPoint::BeforePush),
        ..Default::default()
    })
    .unwrap_err();
    assert_eq!(a.human().sync_state().unwrap().unpushed, 1);
    a.sync().unwrap();

    // P-merge moved B's branch, then B died before writing the incoming files.
    b.sync_with(&SyncOptions {
        crash_at: Some(CrashPoint::AfterMergeRef),
        ..Default::default()
    })
    .unwrap_err();
    // The next open materializes them (materialized lags the tip).
    assert_eq!(
        titles(b),
        vec![
            "Committed before the crash",
            "Pushed after the crash",
            "Shared"
        ]
    );
    b.sync().unwrap();
    a.sync().unwrap();
    assert_converged(&ms);
}

#[test]
fn a_checked_out_data_branch_is_refused_and_a_hand_edited_branch_blocks() {
    let w = World::new("sha1");
    let (ms, _) = synced_pair(&w);
    let b = &ms[1];
    let wt = w.root.join("data-checkout");
    w.git(
        &b.code,
        &["worktree", "add", "-q", wt.to_str().unwrap(), BRANCH],
    );
    let err = b.sync().unwrap_err();
    assert_eq!(err.code, ErrorCode::Sync);
    assert!(err.message.contains("is checked out at"), "{}", err.message);

    // The user deletes a change on the branch and commits it.
    let month = std::fs::read_dir(wt.join("ops"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let file = std::fs::read_dir(&month)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::remove_file(&file).unwrap();
    w.git(&wt, &["commit", "-q", "-am", "delete a change by hand"]);
    w.git(
        &b.code,
        &["worktree", "remove", "--force", wt.to_str().unwrap()],
    );
    let materialized = std::fs::read_to_string(b.human_blocked().locations().materialized_path())
        .unwrap()
        .trim()
        .to_string();
    let err = b.try_open(None).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidData);
    assert!(
        err.message.contains("changed outside Matyan"),
        "{}",
        err.message
    );
    let d = b.human_blocked().doctor(DoctorOptions::default()).unwrap();
    let git = d.checks.iter().find(|c| c.name == "git").unwrap();
    assert_eq!(git.level, Level::Fail);
    assert!(
        git.details.iter().any(|x| x.contains("git update-ref")),
        "{:?}",
        git.details
    );
    // Restoring the tip as doctor says opens the project again.
    w.git(
        &b.code.join(".git"),
        &["update-ref", &format!("refs/heads/{BRANCH}"), &materialized],
    );
    assert_eq!(titles(b), vec!["Shared"]);
    b.sync().unwrap();
}

#[test]
fn a_changed_committed_file_blocks_the_sync_and_doctor_fix_restores_it() {
    let w = World::new("sha1");
    let (ms, _) = synced_pair(&w);
    let b = &ms[1];
    let dir = b.human().locations().project_dir.clone();
    let listing = matyan_store::changes::list_ops(&dir).unwrap();
    let f = &listing.files[0];
    let mut bytes = std::fs::read(&f.path).unwrap();
    let original = bytes.clone();
    bytes.insert(1, b' ');
    std::fs::write(&f.path, &bytes).unwrap();
    // Same directory mtime: a refresh doesn't see it, the sync's stat sweep does.
    let err = b.sync().unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidData);
    assert!(err.message.contains("modified"), "{}", err.message);
    let d = b
        .human_blocked()
        .doctor(DoctorOptions {
            fix: true,
            ..Default::default()
        })
        .unwrap();
    assert!(
        d.fixed.iter().any(|x| x.contains("from git")),
        "{:?}",
        d.fixed
    );
    assert_eq!(std::fs::read(&f.path).unwrap(), original);
    b.sync().unwrap();

    // A touched file with the same bytes is fine.
    let now = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    let file = std::fs::File::options().write(true).open(&f.path).unwrap();
    file.set_modified(now).unwrap();
    drop(file);
    b.sync().unwrap();
}

#[test]
fn a_duplicate_replica_is_detected_and_replaced() {
    let w = World::new("sha1");
    let (mut ms, _) = synced_pair(&w);
    let c = w.clone_machine("c");
    // C's state dir claims B's replica ID (a copied home that kept its path).
    let b_id = ms[1].human().replica_id().cloned();
    let b_id = match b_id {
        Some(id) => id,
        None => {
            create(&mut ms[1].human(), "B writes once");
            ms[1].sync().unwrap();
            ms[1].human().replica_id().cloned().unwrap()
        }
    };
    let mut e = c.human();
    create(&mut e, "C, as B's replica");
    let rp = e.locations().replica_path();
    let mut r: serde_json::Value = serde_json::from_slice(&std::fs::read(&rp).unwrap()).unwrap();
    r["id"] = json!(b_id.to_string());
    std::fs::write(&rp, serde_json::to_vec(&r).unwrap()).unwrap();
    drop(e);
    create(&mut c.human(), "Written with the duplicated ID");
    c.sync().unwrap();
    let report = ms[1].sync().unwrap();
    assert!(
        report
            .warnings
            .iter()
            .any(|x| x.kind == "duplicate_replica"),
        "{report:?}"
    );
    let now = ms[1].human().replica_id().cloned().unwrap();
    assert_ne!(now, b_id);
    ms.push(c);
    for m in &ms {
        m.sync().unwrap();
    }
    assert_converged(&ms);
}

#[test]
fn concurrent_status_edits_conflict_and_resolve_across_machines() {
    let w = World::new("sha1");
    let (ms, id) = synced_pair(&w);
    let (a, b) = (&ms[0], &ms[1]);
    a.clock.advance(1000);
    b.clock.advance(2000);
    a.human()
        .update(&UpdateRequest {
            id: id.clone(),
            priority: Some(0),
            ..Default::default()
        })
        .unwrap();
    b.human()
        .update(&UpdateRequest {
            id: id.clone(),
            priority: Some(4),
            ..Default::default()
        })
        .unwrap();
    a.sync().unwrap();
    let rb = b.sync().unwrap();
    assert_eq!(rb.new_conflicts.len(), 1, "{rb:?}");
    let ra = a.sync().unwrap();
    assert_eq!(ra.new_conflicts.len(), 1);
    assert_eq!(ra.new_conflicts[0].id, rb.new_conflicts[0].id);
    let cid = ra.new_conflicts[0].id.clone();
    for m in [a, b] {
        let inbox = m.human().inbox().unwrap();
        assert_eq!(inbox.conflicts.len(), 1);
        assert_eq!(inbox.conflicts[0].id, cid);
    }
    // Resolve on A; after syncing, B sees it resolved.
    a.human()
        .update(&UpdateRequest {
            id: id.clone(),
            resolve: vec![cid.clone()],
            choice: Some(Choice::Keep),
            ..Default::default()
        })
        .unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    assert!(b.human().inbox().unwrap().conflicts.is_empty());
    assert!(a.human().inbox().unwrap().conflicts.is_empty());
    assert_converged(&ms);
}

#[test]
fn offline_keeps_the_local_commit() {
    let w = World::new("sha1");
    let (ms, _) = synced_pair(&w);
    let a = &ms[0];
    create(&mut a.human(), "Offline work");
    let moved = w.root.join("code.git.away");
    std::fs::rename(&w.code_remote, &moved).unwrap();
    let err = a.sync().unwrap_err();
    assert_eq!(err.code, ErrorCode::Sync);
    let r = err.sync.unwrap();
    assert_eq!(r.committed, 1);
    assert!(r.git_stderr.is_some());
    let s = a.human().sync_state().unwrap();
    assert_eq!(s.pending, 0);
    assert!(s.last_error.is_some());
    std::fs::rename(&moved, &w.code_remote).unwrap();
    let r = a.sync().unwrap();
    assert_eq!(r.pushed, 1);
    assert!(a.human().sync_state().unwrap().last_error.is_none());
}

#[test]
fn a_pending_invalid_change_is_never_committed() {
    let w = World::new("sha1");
    let (ms, _) = synced_pair(&w);
    let a = &ms[0];
    let e = a.human();
    let ops = e.locations().project_dir.join("ops").join("2026-12");
    std::fs::create_dir_all(&ops).unwrap();
    drop(e);
    // A change written into the data dir by hand, with damaged bytes.
    let mut e = a.human();
    let change = Change {
        v: 1,
        hlc: Hlc::new(w.base_ms + 5, 0),
        replica: ReplicaId::parse("zz0ther0rep").unwrap(),
        actor: Actor {
            kind: ActorKind::Human,
            name: "eve".into(),
            machine: "a".into(),
            model: None,
            session: None,
            extra: BTreeMap::new(),
        },
        seen: BTreeMap::new(),
        ops: vec![Op::Note {
            ticket: TicketId::parse(&create(&mut e, "T")).unwrap(),
            kind: "comment".into(),
            body: "hello".into(),
        }],
        extra: BTreeMap::new(),
    };
    let (rel, bytes, _) = encode_valid(&change).unwrap();
    let dir = e.locations().project_dir.clone();
    drop(e);
    let path = matyan_store::fsutil::join_rel(&dir, &rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut bad = bytes.clone();
    bad.insert(1, b' ');
    std::fs::write(&path, &bad).unwrap();
    // The refresh before P-commit already refuses it: the project doesn't open.
    let err = a.try_open(None).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidData, "{err}");
    std::fs::write(&path, &bytes).unwrap();
    let r = a.sync().unwrap();
    assert_eq!(r.committed, 2);
}
