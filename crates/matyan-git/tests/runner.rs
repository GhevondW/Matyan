//! How git is run (runtime.md section 9.2): timeouts, the version check, identity, object
//! formats, the hooks dir and stale locks.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use common::*;
use matyan_git::{BranchSource, Git, GitError, ObjectFormat, ObjectId, RemoteFailure, Repo};

/// A code repo whose `origin` is an ssh URL, and a [`Git`] whose `GIT_SSH_COMMAND` is a
/// fake ssh that records its pid and hangs: a stuck network command, with no network. The
/// hang starts as soon as git connects, so the timeout always catches it.
fn hanging_ssh(env: &TestEnv) -> (Git, PathBuf, PathBuf) {
    let code = env.code_repo("code", None);
    env.ok(
        &code,
        &["remote", "add", "origin", "ssh://example.invalid/data.git"],
    );
    let pid_file = env.path("ssh.pid");
    let script = env.path("fake-ssh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho $$ > \"{}\"\nexec sleep 20\n",
            sh_path(&pid_file)
        ),
    )
    .unwrap();
    make_executable(&script);
    let ssh = format!("sh '{}'", sh_path(&script));
    (env.git_with(&[("GIT_SSH_COMMAND", &ssh)]), code, pid_file)
}

fn open_with_timeout(git: &Git, env: &TestEnv, code: &Path, interactive: bool) -> Repo {
    let g = code.join(".git");
    let opts = env
        .opts(&g.join("matyan/state"), "t")
        .network_timeout(Duration::from_secs(3))
        .interactive(interactive);
    let repo = Repo::open(git, &g, opts).unwrap();
    let db = repo
        .ensure_data_branch(BRANCH, Some("origin"), "matyan: init")
        .unwrap();
    assert_eq!(db.source, BranchSource::Created);
    repo
}

/// Waits until the process is gone (`kill -0` fails), at most 5 s.
#[cfg(unix)]
fn assert_process_gone(pid_file: &Path) {
    let pid = std::fs::read_to_string(pid_file).expect("the fake ssh ran");
    let pid = pid.trim().to_string();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let alive = std::process::Command::new("kill")
            .args(["-0", &pid])
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !alive {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "process {pid} survived the timeout"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn timeout_kills_the_process_group(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let (git, code, pid_file) = hanging_ssh(&env);
    let repo = open_with_timeout(&git, &env, &code, false);
    let start = Instant::now();
    let err = repo.fetch_branch("origin", BRANCH).unwrap_err();
    let took = start.elapsed();
    assert!(matches!(err, GitError::Timeout { .. }), "{err}");
    assert_eq!(err.to_string(), "git fetch timed out after 3 s");
    assert_eq!(err.remote_failure(), RemoteFailure::Offline);
    assert!(took < Duration::from_secs(15), "took {took:?}");
    // The user's GIT_SSH_COMMAND was kept (not replaced by `ssh -o BatchMode=yes`).
    assert!(pid_file.exists(), "the fake ssh did not run");
    // On Unix the fake ssh (a grandchild, holding git's pipes) died with the group.
    #[cfg(unix)]
    assert_process_gone(&pid_file);
}

fn timeout_in_interactive_mode_still_returns(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let (git, code, pid_file) = hanging_ssh(&env);
    let repo = open_with_timeout(&git, &env, &code, true);
    let tip = repo.resolve_ref("refs/heads/matyan-data").unwrap().unwrap();
    let start = Instant::now();
    let err = repo.push_branch("origin", &tip, BRANCH).unwrap_err();
    assert!(err.is_timeout(), "{err}");
    assert_eq!(err.to_string(), "git push timed out after 3 s");
    // Only git itself is killed; the grandchild may hold the pipes for a bounded time.
    assert!(
        start.elapsed() < Duration::from_secs(15),
        "{:?}",
        start.elapsed()
    );
    assert!(pid_file.exists());
}

fn object_format_and_empty_tree(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let bare = env.bare_remote("r.git");
    let repo = Repo::open(&env.git, &bare, env.opts(&env.path("lock"), "m")).unwrap();
    assert_eq!(repo.object_format(), format);
    let empty = repo.empty_tree().unwrap();
    assert_eq!(empty.format(), format);
    let known = match format {
        ObjectFormat::Sha1 => "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
        ObjectFormat::Sha256 => "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321",
    };
    assert_eq!(empty.as_str(), known);
    let via_hash = repo
        .command(["hash-object", "-t", "tree", "--stdin"])
        .stdin(Vec::new())
        .run()
        .unwrap();
    assert_eq!(via_hash.stdout_text().trim(), known);
    let blob = repo.hash_bytes(b"hello\n", false).unwrap();
    assert_eq!(blob.as_str().len(), format.hex_len());
    assert!(matches!(
        repo.read_blob(&blob),
        Err(GitError::MissingObject(_))
    ));
    let stored = repo.hash_bytes(b"hello\n", true).unwrap();
    assert_eq!(repo.read_blob(&stored).unwrap(), b"hello\n");
    let wrong = ObjectId::parse(&"1".repeat(format.hex_len())).unwrap();
    assert!(matches!(
        repo.read_blob(&wrong),
        Err(GitError::MissingObject(_))
    ));
}

fn blobs_are_read_in_chunks(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let bare = env.bare_remote("r.git");
    let repo = Repo::open(&env.git, &bare, env.opts(&env.path("lock"), "m")).unwrap();
    let dir = env.path("files");
    std::fs::create_dir_all(&dir).unwrap();
    // Two `cat-file --batch` chunks (1000 each) and three `hash-object` chunks (500 each).
    // More files only slow a Windows runner down (each one is created, scanned and stored).
    let n = 1100;
    let paths: Vec<std::path::PathBuf> = (0..n)
        .map(|i| {
            let p = dir.join(format!("f{i}.json"));
            std::fs::write(&p, format!("{{\"i\":{i}}}\n")).unwrap();
            p
        })
        .collect();
    let ids = repo.hash_files(&paths, true).unwrap();
    assert_eq!(ids.len(), n);
    let mut count = 0;
    for (i, blob) in repo.blobs(&ids).enumerate() {
        let blob = blob.unwrap();
        assert_eq!(blob.id, ids[i]);
        assert_eq!(blob.data, format!("{{\"i\":{i}}}\n").into_bytes());
        count += 1;
    }
    assert_eq!(count, n);
}

fn fallback_identity(format: ObjectFormat) {
    // No identity anywhere, and git forbidden to guess one.
    let env = TestEnv::with_identity(format, false);
    env.set_global("user.useConfigOnly", "true");
    let bare = env.bare_remote("r.git");
    let repo = Repo::open(&env.git, &bare, env.opts(&env.path("lock"), "box")).unwrap();
    let db = repo
        .ensure_data_branch(BRANCH, None, "matyan: init")
        .unwrap();
    let who = repo
        .command([
            "show",
            "-s",
            "--format=%an <%ae>|%cn <%ce>",
            db.tip.as_str(),
        ])
        .run()
        .unwrap();
    assert_eq!(
        who.stdout_text().trim(),
        "matyan <matyan@box.invalid>|matyan <matyan@box.invalid>"
    );

    // With GIT_AUTHOR_*/GIT_COMMITTER_* set, those win.
    let env = TestEnv::new(format);
    let bare = env.bare_remote("r.git");
    let repo = Repo::open(&env.git, &bare, env.opts(&env.path("lock"), "box")).unwrap();
    let db = repo
        .ensure_data_branch(BRANCH, None, "matyan: init")
        .unwrap();
    let who = repo
        .command(["show", "-s", "--format=%an <%ae>", db.tip.as_str()])
        .run()
        .unwrap();
    assert_eq!(who.stdout_text().trim(), "Test User <test@example.invalid>");
}

fn stale_ref_locks_are_removed(format: ObjectFormat) {
    let env = TestEnv::new(format);
    let bare = env.bare_remote("r.git");
    let repo = Repo::open(&env.git, &bare, env.opts(&env.path("lock"), "m")).unwrap();
    repo.ensure_data_branch(BRANCH, None, "matyan: init")
        .unwrap();
    let lock = bare.join("refs").join("heads").join("matyan-data.lock");
    std::fs::write(&lock, b"").unwrap();
    let names = ["refs/heads/matyan-data", "refs/remotes/origin/matyan-data"];
    assert!(
        repo.remove_stale_ref_locks(&names, Duration::from_secs(60))
            .unwrap()
            .is_empty(),
        "a fresh lock is kept"
    );
    let old = SystemTime::now() - Duration::from_secs(120);
    std::fs::File::options()
        .write(true)
        .open(&lock)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let removed = repo
        .remove_stale_ref_locks(&names, Duration::from_secs(60))
        .unwrap();
    assert_eq!(removed, std::slice::from_ref(&lock));
    assert!(!lock.exists());
}

both_formats!(
    timeout_kills_the_process_group,
    timeout_in_interactive_mode_still_returns,
    object_format_and_empty_tree,
    blobs_are_read_in_chunks,
    fallback_identity,
    stale_ref_locks_are_removed,
);

#[test]
fn version_is_checked() {
    let env = TestEnv::new(ObjectFormat::Sha1);
    assert!(env.git.version().is_supported());
    let missing = Git::new(env.path("no-such-git"));
    assert!(
        matches!(missing, Err(GitError::Spawn { .. })),
        "{missing:?}"
    );
}

#[cfg(unix)]
#[test]
fn old_or_unknown_git_is_refused() {
    let env = TestEnv::new(ObjectFormat::Sha1);
    let old = env.path("old-git");
    std::fs::write(&old, "#!/bin/sh\necho 'git version 2.30.2'\n").unwrap();
    make_executable(&old);
    let err = Git::new(&old).unwrap_err();
    assert_eq!(
        err.to_string(),
        "git 2.31 or later is required (found git 2.30.2)"
    );
    let odd = env.path("odd-git");
    std::fs::write(&odd, "#!/bin/sh\necho 'something else'\n").unwrap();
    make_executable(&odd);
    assert!(matches!(
        Git::new(&odd),
        Err(GitError::UnknownVersion { .. })
    ));
}

#[test]
fn the_hooks_dir_must_be_empty() {
    let env = TestEnv::new(ObjectFormat::Sha1);
    let bare = env.bare_remote("r.git");
    let lock = env.path("lock");
    std::fs::create_dir_all(lock.join("no-hooks")).unwrap();
    std::fs::write(lock.join("no-hooks").join("post-commit"), "#!/bin/sh\n").unwrap();
    let err = Repo::open(&env.git, &bare, env.opts(&lock, "m")).unwrap_err();
    assert!(matches!(err, GitError::InvalidInput(_)), "{err}");
    let not_repo = env.path("plain");
    std::fs::create_dir_all(&not_repo).unwrap();
    let err = Repo::open(&env.git, &not_repo, env.opts(&env.path("lock2"), "m")).unwrap_err();
    assert!(matches!(err, GitError::NotARepository { .. }), "{err}");
}
