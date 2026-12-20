//! Regression tests of the engine-sync review (part 5): the validity gate and P-reconcile
//! refuse a project directory that escapes the data dir, a repo-mode path with an `ops`
//! segment is refused, refreshes and rebuilds keep pending changes and the block on invalid
//! data (runtime.md sections 6, 7, 10 and 17; format.md section 10), sync's report and trust
//! check, and `config --machine` writes under `config.lock`.

mod common;
#[path = "common/machines.rs"]
mod machines;

use std::collections::BTreeMap;

use common::Fixture;
#[cfg(unix)]
use machines::assert_converged;
use machines::{BRANCH, Machine, World};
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

/// Two machines that already exchanged one ticket.
fn synced_pair(w: &World) -> (Vec<Machine>, String) {
    let ms = w.branch_machines(&["a", "b"]);
    let id = create(&mut ms[0].human(), "Shared");
    ms[0].sync().unwrap();
    ms[1].sync().unwrap();
    ms[0].sync().unwrap();
    (ms, id)
}

/// A valid change by another replica that sets the priority of `ticket`, at `wall_ms`.
fn foreign_change(ticket: &str, wall_ms: u64) -> Change {
    Change {
        v: 1,
        hlc: Hlc::new(wall_ms, 0),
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
            ticket: TicketId::parse(ticket).unwrap(),
            field: "priority".into(),
            value: json!(0),
        }],
        extra: BTreeMap::new(),
    }
}

/// The human of a `dir:` fixture, opened even when the data is invalid (for `doctor`).
fn blocked_doctor(f: &Fixture) -> Engine {
    let mut opts = f.options(None);
    opts.allow_blocked = true;
    Engine::open(opts).unwrap()
}

/// `git mktree` in `dir` with `input` on stdin; the new tree's ID.
fn mktree(w: &World, dir: &std::path::Path, input: &str) -> String {
    use std::io::Write;
    let mut child = std::process::Command::new("git")
        .arg("mktree")
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env("GIT_CONFIG_GLOBAL", w.root.join("gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "git mktree failed");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

// ----- the gate and P-reconcile ---------------------------------------------------------------

#[test]
fn an_incoming_path_with_a_dot_dot_segment_is_refused() {
    let w = World::new("sha1");
    let (ms, id) = synced_pair(&w);
    let b = &ms[1];
    // A valid change at `../ops/<month>/<name>.json`: git accepts such a tree without fsck,
    // and joined onto the data dir it would land outside it.
    let change = foreign_change(&id, w.base_ms);
    let enc = change.encode().unwrap();
    let rel = matyan_core::layout::relative_path(change.hlc, &enc.id);
    let segs: Vec<&str> = rel.split('/').collect();
    let file = w.root.join("escape.json");
    std::fs::write(&file, &enc.bytes).unwrap();
    let remote = &w.code_remote;
    let blob = w
        .git(
            remote,
            &["hash-object", "-w", "--no-filters", file.to_str().unwrap()],
        )
        .trim()
        .to_string();
    let t3 = mktree(&w, remote, &format!("100644 blob {blob}\t{}\n", segs[2]));
    let t2 = mktree(&w, remote, &format!("040000 tree {t3}\t{}\n", segs[1]));
    let t1 = mktree(&w, remote, &format!("040000 tree {t2}\tops\n"));
    let branch_ref = format!("refs/heads/{BRANCH}");
    let tip = w
        .git(remote, &["rev-parse", &branch_ref])
        .trim()
        .to_string();
    let mut root = w.git(remote, &["ls-tree", &tip]);
    root.push_str(&format!("040000 tree {t1}\t..\n"));
    let t0 = mktree(&w, remote, &root);
    let commit = w
        .git(remote, &["commit-tree", &t0, "-p", &tip, "-m", "escape"])
        .trim()
        .to_string();
    w.git(remote, &["update-ref", &branch_ref, &commit]);

    let tip_before = b.tip(&w, BRANCH);
    let err = b.sync().unwrap_err();
    assert_eq!(err.code, ErrorCode::RemoteInvalid, "{err}");
    let r = err.sync.unwrap();
    // Refused by the gate (`bad_path`), or earlier by the diff classification.
    assert!(
        r.rejected.iter().any(|x| x.path.starts_with("../")),
        "{:?}",
        r.rejected
    );
    assert_eq!(b.tip(&w, BRANCH), tip_before);
    let data_dir = b.human().locations().data_dir.clone();
    assert!(!data_dir.parent().unwrap().join("ops").exists());
}

#[test]
fn a_project_path_with_an_ops_segment_is_refused() {
    let w = World::new("sha1");
    let m = w.machine_at("x", w.root.join("x"));
    std::fs::create_dir_all(&m.code).unwrap();
    std::fs::write(
        m.code.join(".matyan.toml"),
        format!(
            "matyan = 1\nproject = \"demo\"\nprefix = \"mt\"\ndata = 'repo:{}#team/ops'\n",
            w.data_remote.display()
        ),
    )
    .unwrap();
    let err = m.try_open(None).unwrap_err();
    assert_eq!(err.code, ErrorCode::Arg, "{err}");
    assert!(err.message.contains("`ops` segment"), "{}", err.message);
    // Refused before the clone: nothing was written to the data repo.
    assert!(
        !m.home.join("repos").exists() || {
            std::fs::read_dir(m.home.join("repos"))
                .unwrap()
                .flatten()
                .all(|d| !d.path().join("git").exists())
        }
    );
}

// ----- refresh and rebuild --------------------------------------------------------------------

#[test]
fn a_full_refresh_ingests_a_file_whose_directory_kept_its_mtime() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(&mut e, "Listed");
    let dir = f.data_dir();
    let change = foreign_change(&id, e.now_ms() + 1000);
    let (rel, bytes, _) = matyan_core::validate::encode_valid(&change).unwrap();
    let month_dir = dir.join(&rel).parent().unwrap().to_path_buf();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let set_old = || {
        std::fs::File::open(&month_dir)
            .unwrap()
            .set_modified(old)
            .unwrap()
    };
    set_old();
    e.refresh_full().unwrap();
    let before = e.index().change_count().unwrap();
    // A copy tool or a network file system can leave the directory's mtime as it was.
    std::fs::write(dir.join(&rel), &bytes).unwrap();
    set_old();
    e.refresh().unwrap();
    assert_eq!(
        e.index().change_count().unwrap(),
        before,
        "a plain refresh trusts the mtime"
    );
    let r = e.refresh_full().unwrap();
    assert_eq!(r.ingested, 1);
    assert_eq!(e.index().change_count().unwrap(), before + 1);
}

#[test]
fn doctor_fix_runs_before_rebuild_so_a_deleted_pending_file_survives() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(&mut e, "Only the index has it");
    let dir = f.data_dir();
    for (rel, _) in f.change_files() {
        std::fs::remove_file(dir.join(rel)).unwrap();
    }
    drop(e);
    let mut d = blocked_doctor(&f);
    let r = d.doctor(DoctorOptions::default()).unwrap();
    let index = r.checks.iter().find(|c| c.name == "index").unwrap();
    assert_eq!(index.level, Level::Fail);
    assert!(
        index.details[0].contains("--fix` first"),
        "{:?}",
        index.details
    );
    let r = d
        .doctor(DoctorOptions {
            fix: true,
            rebuild: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.exit_code(), 0, "{:#?} {:?}", r.checks, r.fixed);
    assert_eq!(
        f.human().ticket(&id).unwrap().ticket.title,
        "Only the index has it"
    );
}

#[test]
fn a_rebuild_with_an_invalid_file_is_rolled_back_and_fix_rewrites_it() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(&mut e, "Edited in place");
    let dir = f.data_dir();
    // Changed in place: the directory's mtime stays, so refreshes keep serving the index copy.
    let files = f.change_files();
    for (rel, _) in &files {
        let p = dir.join(rel);
        let mut bytes = std::fs::read(&p).unwrap();
        bytes.insert(1, b' ');
        std::fs::write(&p, bytes).unwrap();
    }
    drop(e);
    let mut d = blocked_doctor(&f);
    let r = d
        .doctor(DoctorOptions {
            rebuild: true,
            ..Default::default()
        })
        .unwrap();
    assert!(
        r.fixed.iter().any(|x| x.contains("not rebuilt")),
        "{:?}",
        r.fixed
    );
    // The rebuild found it, so the project stays blocked (runtime.md sections 7 and 17), for
    // new processes and for the next command of this one.
    let err = Engine::open(f.options(None)).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidData, "{err}");
    assert_eq!(err.invalid_files[0].path, files[0].0);
    assert_eq!(d.refresh().unwrap_err().code, ErrorCode::InvalidData);
    // The index kept its copies, so --fix can rewrite the files.
    let r = d
        .doctor(DoctorOptions {
            fix: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.exit_code(), 0, "{:#?} {:?}", r.checks, r.fixed);
    assert_eq!(
        f.human().ticket(&id).unwrap().ticket.title,
        "Edited in place"
    );
}

#[test]
fn a_stray_file_outside_the_month_directories_unblocks_once_removed() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(&mut e, "Stray neighbour");
    let stray = f.data_dir().join("ops").join("stray.json");
    std::fs::write(&stray, b"{}\n").unwrap();
    drop(e);
    // Only a rebuild lists the top of ops/; it records the file and blocks the project.
    let mut d = blocked_doctor(&f);
    d.doctor(DoctorOptions {
        rebuild: true,
        ..Default::default()
    })
    .unwrap();
    let err = Engine::open(f.options(None)).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidData);
    assert_eq!(err.invalid_files[0].path, "ops/stray.json");
    std::fs::remove_file(&stray).unwrap();
    assert_eq!(
        f.human().ticket(&id).unwrap().ticket.title,
        "Stray neighbour"
    );
}

#[test]
fn a_rebuild_with_the_data_dir_missing_keeps_the_pending_changes() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(&mut e, "Only pending");
    let dir = e.locations().project_dir.clone();
    std::fs::remove_dir_all(&dir).unwrap();
    // The rebuild restores the data dir from the index's copies before listing it.
    let r = e
        .doctor(DoctorOptions {
            rebuild: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.exit_code(), 0, "{:#?} {:?}", r.checks, r.fixed);
    assert_eq!(f.human().ticket(&id).unwrap().ticket.title, "Only pending");
    assert_eq!(f.change_files().len(), 1);
}

// ----- the block on local invalid data persists ------------------------------------------------

#[test]
fn a_committed_file_changed_in_place_blocks_every_command_until_fixed() {
    let w = World::new("sha1");
    let (ms, id) = synced_pair(&w);
    let b = &ms[1];
    // A process that is already running (an MCP server), with `sync_before_claim` on.
    b.human()
        .config_set("sync_before_claim", json!(true))
        .unwrap();
    let mut agent = b.agent("claude", "bbbb2222");
    let dir = b.human().locations().project_dir.clone();
    let (rel, original) = b.data_files().into_iter().next().unwrap();
    let mut bytes = original.clone();
    bytes.insert(1, b' ');
    std::fs::write(dir.join(&rel), &bytes).unwrap();
    // Same directory mtime: a refresh doesn't see it; the sync's stat sweep does.
    let err = b.sync().unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidData, "{err}");
    // From then on the project is blocked everywhere (runtime.md section 17).
    let err = b.try_open(None).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidData, "{err}");
    assert_eq!(err.invalid_files[0].path, rel);
    let claim = ClaimRequest {
        id: id.clone(),
        ..Default::default()
    };
    assert_eq!(
        agent.claim(&claim).unwrap_err().code,
        ErrorCode::InvalidData
    );
    // `doctor --fix` restores the file from git, which unblocks.
    b.human_blocked()
        .doctor(DoctorOptions {
            fix: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(std::fs::read(dir.join(&rel)).unwrap(), original);
    agent.claim(&claim).unwrap();
    b.sync().unwrap();
}

#[test]
fn a_pending_file_changed_in_place_blocks_every_command_until_fixed() {
    let w = World::new("sha1");
    let (ms, _) = synced_pair(&w);
    let b = &ms[1];
    let before = b.data_files();
    let id = create(&mut b.human(), "Pending, then edited");
    let dir = b.human().locations().project_dir.clone();
    let (rel, original) = b
        .data_files()
        .into_iter()
        .find(|(p, _)| !before.contains_key(p))
        .unwrap();
    let mut bytes = original.clone();
    bytes.insert(1, b' ');
    std::fs::write(dir.join(&rel), &bytes).unwrap();
    // P-commit validates every pending file in full and refuses it.
    let err = b.sync().unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidData, "{err}");
    let err = b.try_open(None).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidData, "{err}");
    assert_eq!(err.invalid_files[0].path, rel);
    // `doctor --fix` rewrites it from the index's copy.
    b.human_blocked()
        .doctor(DoctorOptions {
            fix: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(std::fs::read(dir.join(&rel)).unwrap(), original);
    assert_eq!(
        b.human().ticket(&id).unwrap().ticket.title,
        "Pending, then edited"
    );
    assert_eq!(b.sync().unwrap().committed, 1);
}

// ----- the sync report and trust --------------------------------------------------------------

/// A git wrapper that, on the first `update-ref` of a merge, first moves the data branch of
/// `git_dir` (an empty commit on top), so the merge's compare-and-set fails.
#[cfg(unix)]
fn moving_git(w: &World, git_dir: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let marker = w.root.join("move-once");
    std::fs::write(&marker, "").unwrap();
    let script = w.root.join("moving-git.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n\
             for a in \"$@\"; do\n\
               if [ \"$a\" = 'matyan: merge' ] && [ -f '{marker}' ]; then\n\
                 rm -f '{marker}'\n\
                 t=$(git --git-dir='{gd}' rev-parse 'refs/heads/{BRANCH}^{{tree}}')\n\
                 c=$(git --git-dir='{gd}' -c user.name=race -c user.email=race@example.invalid \
                     commit-tree \"$t\" -p 'refs/heads/{BRANCH}' -m race)\n\
                 git --git-dir='{gd}' update-ref 'refs/heads/{BRANCH}' \"$c\"\n\
               fi\n\
             done\n\
             exec git \"$@\"\n",
            marker = marker.display(),
            gd = git_dir.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

#[cfg(unix)]
#[test]
fn a_branch_moved_during_the_merge_is_reported_as_an_error() {
    let w = World::new("sha1");
    let (ms, _) = synced_pair(&w);
    let (a, b) = (&ms[0], &ms[1]);
    create(&mut a.human(), "From A");
    a.sync().unwrap();
    create(&mut b.human(), "From B");
    let mut o = b.options(None);
    o.git_exe = moving_git(&w, &b.git_dir());
    let err = Engine::open(o)
        .unwrap()
        .sync(&SyncOptions::default())
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Sync, "{err}");
    assert!(err.message.contains("moved during the merge"), "{err}");
    let r = err.sync.unwrap();
    assert_eq!(r.status, SyncStatus::Error, "{r:?}");
    // Nothing was lost: the next syncs finish the job.
    b.sync().unwrap();
    a.sync().unwrap();
    assert_converged(&ms);
}

#[test]
fn an_untrusted_dir_mode_project_refuses_sync() {
    let f = Fixture::dir_mode();
    assert!(f.human().revoke_trust().unwrap());
    let mut e = f.human();
    assert!(!e.is_trusted());
    let err = e.sync(&SyncOptions::default()).unwrap_err();
    assert_eq!(err.code, ErrorCode::Untrusted, "{err}");
}

// ----- machine settings ------------------------------------------------------------------------

#[test]
fn concurrent_machine_settings_do_not_lose_each_other() {
    let tmp = tempfile::tempdir().unwrap();
    let env = matyan_store::Env {
        matyan_home: Some(tmp.path().join("home")),
        ..matyan_store::Env::default()
    };
    let keys = ["sync.timeout_s", "sync.push_retries", "lock.timeout_s"];
    for round in 0..15u64 {
        let threads: Vec<_> = keys
            .iter()
            .enumerate()
            .map(|(i, key)| {
                let env = env.clone();
                let key = key.to_string();
                std::thread::spawn(move || {
                    machine::machine_config_set(&env, &key, &json!(round * 3 + i as u64 + 1))
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap().unwrap();
        }
        for (i, key) in keys.iter().enumerate() {
            assert_eq!(
                machine::machine_config_get(&env, key).unwrap(),
                json!(round * 3 + i as u64 + 1),
                "round {round}: {key} was lost"
            );
        }
    }
}
