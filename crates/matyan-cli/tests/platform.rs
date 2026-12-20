//! Platform behavior through the `matyan` binary, on every OS CI runs (Linux, macOS and
//! Windows): the locks of runtime.md section 8 held by another process, including one that is
//! killed (section 16); files that Matyan replaces (temp file and rename, sections 5 and 15)
//! while other handles have them open; and paths longer than Windows' old 260-character limit
//! (`core.longpaths=true`, section 9.2).
//!
//! The other lock holder is this test binary started again (`helper_process`), which takes the
//! lock with std's `File::try_lock`, the same OS lock Matyan uses (`flock` on Unix, `LockFileEx`
//! on Windows), and writes the owner record of section 8 by hand, as another Matyan process
//! would. Processes talk over pipes (`@@` lines on the helper's stdout, `waiting for ...` lines
//! on matyan's stderr), so no step waits on a sleep. Every wait has a generous timeout.
//!
//! Windows: the OS releases a `LockFileEx` lock when the handle closes or the process ends, but
//! Microsoft documents that the release after a process ends may take a moment. After a helper
//! exits, the tests wait until the lock can be taken ([`wait_until_free`]) before they run a
//! command whose lock is only tried once (`views.lock`).

mod common;

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use common::{Machine, Out, World, empty_gitconfig, output};

/// What a helper process does; unset in the test process itself.
const ROLE: &str = "MATYAN_PLATFORM_ROLE";
/// The lock file the helper holds.
const ARG: &str = "MATYAN_PLATFORM_ARG";
/// The longest any step waits for another process.
const WAIT: Duration = Duration::from_secs(90);
/// The command the helper records in the owner file.
const HELPER_COMMAND: &str = "platform-helper";

// ----- the helper process --------------------------------------------------------------------

/// Not a test of its own: the body of the lock-holding helper process. It returns at once when
/// the test harness runs it normally.
#[test]
fn helper_process() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    assert_eq!(role, "hold");
    let path = PathBuf::from(std::env::var_os(ARG).expect("the lock path"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .unwrap();
    file.try_lock().expect("the lock is free");
    let owner = owner_path(&path);
    fs::write(
        &owner,
        format!(
            r#"{{"pid":{},"command":"{HELPER_COMMAND}","since":"2026-12-20T10:00:01.123Z"}}"#,
            std::process::id()
        ),
    )
    .unwrap();
    {
        let mut out = std::io::stdout().lock();
        writeln!(out, "@@ready {}", std::process::id()).unwrap();
        out.flush().unwrap();
    }
    // Hold the lock until the test closes stdin (or kills this process).
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    fs::write(&owner, b"").unwrap();
    file.unlock().unwrap();
    std::process::exit(0);
}

fn owner_path(lock: &Path) -> PathBuf {
    let mut name = lock.file_name().unwrap().to_os_string();
    name.push(".owner");
    lock.with_file_name(name)
}

/// A process holding one lock file.
struct Holder {
    child: Child,
    stdin: Option<ChildStdin>,
    pid: u32,
}

impl Holder {
    fn hold(lock: &Path) -> Holder {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "helper_process",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(ROLE, "hold")
            .env(ARG, lock)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("the test binary starts again");
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel::<String>();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                // The harness prints `test helper_process ... ` before the message.
                if let Some(at) = line.find("@@ready ") {
                    let _ = tx.send(line[at + 8..].trim().to_string());
                }
            }
        });
        let pid = rx
            .recv_timeout(WAIT)
            .expect("the helper takes the lock")
            .parse()
            .unwrap();
        assert_eq!(pid, child.id());
        Holder {
            stdin: child.stdin.take(),
            child,
            pid,
        }
    }

    /// Lets the helper release the lock and exit on its own.
    fn release(mut self) -> ExitStatus {
        drop(self.stdin.take());
        self.child.wait().unwrap()
    }

    /// Kills the helper the hard way (`SIGKILL`, `TerminateProcess`): it cleans up nothing.
    fn kill(mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Waits until nobody holds the lock at `path` (see the module notes on Windows).
fn wait_until_free(path: &Path) {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        match file.try_lock() {
            Ok(()) => {
                file.unlock().unwrap();
                return;
            }
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("{} stays locked: {e:?}", path.display()),
        }
    }
}

/// A `matyan` process that runs while the test watches its stderr.
struct Running {
    child: Child,
    stderr: Receiver<String>,
    stdout: Option<JoinHandle<String>>,
    seen: Vec<String>,
}

impl Running {
    fn start(mut cmd: Command) -> Running {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().expect("matyan starts");
        let mut out = child.stdout.take().unwrap();
        let stdout = thread::spawn(move || {
            let mut s = String::new();
            let _ = out.read_to_string(&mut s);
            s
        });
        let err = child.stderr.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(err).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Running {
            child,
            stderr: rx,
            stdout: Some(stdout),
            seen: Vec::new(),
        }
    }

    /// Waits for a stderr line containing `needle` and returns it.
    fn wait_for_stderr(&mut self, needle: &str) -> String {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.stderr.recv_timeout(left) {
                Ok(line) => {
                    self.seen.push(line.clone());
                    if line.contains(needle) {
                        return line;
                    }
                }
                Err(e) => panic!("no `{needle}` on stderr ({e}); saw {:?}", self.seen),
            }
        }
    }

    fn finish(mut self) -> Out {
        let status = self.child.wait().unwrap();
        let stdout = self.stdout.take().unwrap().join().unwrap();
        let mut stderr = self.seen.join("\n");
        while let Ok(line) = self.stderr.recv_timeout(WAIT) {
            stderr.push('\n');
            stderr.push_str(&line);
        }
        Out {
            code: status.code().unwrap_or(-1),
            stdout,
            stderr,
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ----- projects --------------------------------------------------------------------------------

/// `canonicalize` without Windows' `\\?\` verbatim prefix, which git can't read.
fn canonical(p: &Path) -> PathBuf {
    let c = p.canonicalize().unwrap();
    match c.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) => PathBuf::from(rest),
        None => c,
    }
}

/// A temp root for branch-mode projects with local bare remotes.
struct Lab {
    _tmp: tempfile::TempDir,
    root: PathBuf,
}

impl Lab {
    fn new() -> Lab {
        let tmp = tempfile::tempdir().unwrap();
        let root = canonical(tmp.path());
        Lab { _tmp: tmp, root }
    }

    /// git with an isolated config, as the other CLI tests run it. On Windows it gets
    /// `core.longpaths=true` too, as Matyan's own git commands do (runtime.md section 9.2):
    /// the long-path tests clone and commit at depths where git needs it.
    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let mut c = Command::new("git");
        if cfg!(windows) {
            c.args(["-c", "core.longpaths=true"]);
        }
        let out = c
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", empty_gitconfig())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .stdin(Stdio::null())
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {args:?} in {}: {}",
            dir.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    }

    /// A bare remote `<name>` under the root.
    fn remote(&self, name: &str) -> PathBuf {
        let remote = self.root.join(name);
        self.git(
            &self.root,
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                remote.to_str().unwrap(),
            ],
        );
        remote
    }

    /// A code repo at `dir` with one commit and `origin` = `remote`, connected to Matyan in
    /// branch mode (project `demo`, prefix `mt`), its manifest committed and pushed.
    fn branch_project(&self, machine: &str, dir: PathBuf, home: PathBuf, remote: &Path) -> Machine {
        fs::create_dir_all(&dir).unwrap();
        self.git(&dir, &["init", "-q", "-b", "main"]);
        fs::write(dir.join("README.md"), "x\n").unwrap();
        self.git(&dir, &["add", "README.md"]);
        self.git(&dir, &["commit", "-q", "-m", "init"]);
        self.git(&dir, &["remote", "add", "origin", remote.to_str().unwrap()]);
        let m = Machine {
            home,
            dir,
            machine: machine.into(),
            human: format!("{machine}-human"),
        };
        m.ok(&["init", "--prefix", "mt", "--project", "demo"]);
        self.git(&m.dir, &["add", ".matyan.toml"]);
        self.git(&m.dir, &["commit", "-q", "-m", "Connect to Matyan"]);
        self.git(&m.dir, &["push", "-q", "origin", "main"]);
        m
    }

    /// A clone of `remote` at `dir` that trusts the project.
    fn clone_project(&self, machine: &str, dir: PathBuf, home: PathBuf, remote: &Path) -> Machine {
        fs::create_dir_all(&dir).unwrap();
        self.git(
            &self.root,
            &[
                "clone",
                "-q",
                remote.to_str().unwrap(),
                dir.to_str().unwrap(),
            ],
        );
        let m = Machine {
            home,
            dir,
            machine: machine.into(),
            human: format!("{machine}-human"),
        };
        m.ok(&["trust", "--yes"]);
        m
    }
}

/// The state dir (and lock dir) of a branch-mode project.
fn branch_state_dir(m: &Machine) -> PathBuf {
    m.dir.join(".git").join("matyan").join("state")
}

fn views_dir(m: &Machine) -> PathBuf {
    m.dir.join(".matyan").join("views")
}

fn view_path(m: &Machine, id: &str) -> PathBuf {
    views_dir(m).join(format!("{id}.md"))
}

/// The dotfiles that a temp-file-and-rename left in `dir`.
fn temp_files(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with('.') && n.ends_with(".tmp"))
        .collect()
}

fn read_all(f: &mut File) -> String {
    let mut s = String::new();
    f.read_to_string(&mut s).unwrap();
    s
}

// ----- locks (runtime.md section 8) ------------------------------------------------------------

/// A write that finds `write.lock` held by another process waits for it (the CLI says who holds
/// it, from the owner record, after 2 s), and finishes as soon as the holder dies, even when it
/// is killed without any cleanup: the OS releases the lock and the stale owner record is
/// ignored.
#[test]
fn a_write_waits_for_another_process_and_survives_its_crash() {
    let w = World::new();
    let m = w.laptop();
    m.create("Before", &[]);
    let lock = m.dir.join(".matyan").join("state").join("write.lock");
    let holder = Holder::hold(&lock);

    let mut create = Running::start(m.cmd(&["create", "While locked", "-q"]));
    let line = create.wait_for_stderr("waiting for the write lock");
    assert!(
        line.contains(&format!("(held by pid {}, {HELPER_COMMAND}, ", holder.pid)),
        "{line}"
    );
    holder.kill();
    let out = create.finish();
    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    let id = out.stdout.trim().to_string();

    let list = m.json(&["list"]);
    assert_eq!(list["total"], 2, "{list}");
    assert!(
        list["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == id.as_str()),
        "{list}"
    );
    assert_eq!(m.change_count(), 2);
}

/// A write lock that stays busy ends in `E_LOCKED` (exit 10) after `MATYAN_LOCK_TIMEOUT`, with
/// the message of section 8 naming the other process; nothing is written. After the holder
/// releases the lock, writes work again.
#[test]
fn a_write_lock_that_stays_busy_ends_in_e_locked() {
    let w = World::new();
    let m = w.laptop();
    m.create("Before", &[]);
    let lock = m.dir.join(".matyan").join("state").join("write.lock");
    let holder = Holder::hold(&lock);

    let mut c = m.cmd(&["create", "Never written", "--json"]);
    c.env("MATYAN_LOCK_TIMEOUT", "1");
    let start = Instant::now();
    let o = output(c);
    assert!(start.elapsed() >= Duration::from_secs(1));
    assert_eq!(o.code, 10, "{}\n{}", o.stdout, o.stderr);
    let v = o.json();
    assert_eq!(v["error"]["code"], "E_LOCKED", "{v}");
    let msg = v["error"]["message"].as_str().unwrap();
    assert!(
        msg.starts_with("the write lock of project demo was held for "),
        "{msg}"
    );
    assert!(
        msg.contains(&format!(
            "by pid {} ({HELPER_COMMAND} since 10:00:01 UTC)",
            holder.pid
        )),
        "{msg}"
    );
    assert!(msg.contains("nothing was changed"), "{msg}");
    assert_eq!(m.change_count(), 1);

    assert!(holder.release().success());
    m.create("After", &[]);
    assert_eq!(m.change_count(), 2);
}

/// `views.lock` is tried once (section 8): while another process holds it, writes still
/// succeed at once and the views are simply not regenerated; once the holder is gone (killed
/// here), the next command catches up.
#[test]
fn a_busy_views_lock_skips_the_views_until_it_is_free() {
    let w = World::new();
    let m = w.laptop();
    let seen = m.create("Seen", &[]);
    assert!(view_path(&m, &seen).is_file());
    let lock = m.dir.join(".matyan").join("views.lock");
    let holder = Holder::hold(&lock);

    let unseen = m.create("Not in a view yet", &[]);
    assert!(!view_path(&m, &unseen).exists());
    let o = m.ok(&["views", "regen"]);
    assert!(!o.stderr.contains("error"), "{}", o.stderr);
    assert!(!view_path(&m, &unseen).exists());

    holder.kill();
    wait_until_free(&lock);
    m.ok(&["list"]);
    let text = fs::read_to_string(view_path(&m, &unseen)).unwrap();
    assert!(text.contains("Not in a view yet"), "{text}");
}

/// Separate processes write at the same time through the one write lock: no write is lost,
/// every change file is valid, and of six agents claiming one ticket exactly one wins.
#[test]
fn parallel_processes_serialize_on_the_write_lock() {
    const WRITERS: usize = 8;
    const CLAIMERS: usize = 6;
    let w = World::new();
    let m = w.laptop();
    let children: Vec<Child> = (0..WRITERS)
        .map(|i| {
            let mut c = m.cmd(&["create", &format!("parallel {i}"), "-q"]);
            c.stdout(Stdio::piped()).stderr(Stdio::piped());
            c.spawn().unwrap()
        })
        .collect();
    let mut ids = Vec::new();
    for c in children {
        let o = c.wait_with_output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        ids.push(String::from_utf8_lossy(&o.stdout).trim().to_string());
    }
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), WRITERS);
    assert_eq!(m.json(&["list"])["total"], WRITERS);
    assert_eq!(m.change_count(), WRITERS);
    let d = m.run(&["doctor"]);
    assert_eq!(d.code, 0, "{}\n{}", d.stdout, d.stderr);

    let contested = &ids[0];
    let claimers: Vec<Child> = (0..CLAIMERS)
        .map(|i| {
            let mut c = m.agent_cmd(
                "claude-code",
                &format!("s{i}"),
                &["claim", contested, "--json"],
            );
            c.stdout(Stdio::piped()).stderr(Stdio::piped());
            c.spawn().unwrap()
        })
        .collect();
    let mut codes = Vec::new();
    for c in claimers {
        let o = c.wait_with_output().unwrap();
        let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
        codes.push(if v["ok"] == true {
            "ok".to_string()
        } else {
            v["error"]["code"].as_str().unwrap().to_string()
        });
    }
    codes.sort();
    let mut want = vec!["E_CLAIMED".to_string(); CLAIMERS - 1];
    want.push("ok".to_string());
    want.sort();
    assert_eq!(codes, want);
}

/// `sync.lock` (section 8): a second sync waits for the running one (and says who holds the
/// lock), then runs its own sync as soon as the lock is free. Its wait is bounded by
/// `[lock] timeout_s` + 2 × `[sync] timeout_s` × (`push_retries` + 1); here 1 + 2 × 1 × 1 = 3 s,
/// then `E_LOCKED`. After a killed holder, sync works again.
#[test]
fn a_sync_waits_for_the_sync_lock_within_its_bound() {
    let lab = Lab::new();
    let remote = lab.remote("code.git");
    let m = lab.branch_project("a", lab.root.join("a"), lab.root.join("home-a"), &remote);
    m.create("To sync", &[]);
    let lock = branch_state_dir(&m).join("sync.lock");

    let holder = Holder::hold(&lock);
    let mut sync = Running::start(m.cmd(&["sync"]));
    let line = sync.wait_for_stderr("waiting for the sync lock");
    assert!(
        line.contains(&format!("(held by pid {}, {HELPER_COMMAND}, ", holder.pid)),
        "{line}"
    );
    assert!(holder.release().success());
    let out = sync.finish();
    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    assert!(out.stdout.contains("pushed"), "{}", out.stdout);

    m.ok(&["config", "--machine", "set", "lock.timeout_s", "1"]);
    m.ok(&["config", "--machine", "set", "sync.timeout_s", "1"]);
    m.ok(&["config", "--machine", "set", "sync.push_retries", "0"]);
    let holder = Holder::hold(&lock);
    let start = Instant::now();
    let o = m.run(&["sync", "--json"]);
    let waited = start.elapsed();
    assert_eq!(o.code, 10, "{}\n{}", o.stdout, o.stderr);
    let v = o.json();
    assert_eq!(v["error"]["code"], "E_LOCKED", "{v}");
    let msg = v["error"]["message"].as_str().unwrap();
    assert!(
        msg.starts_with("the sync lock of project demo was held for "),
        "{msg}"
    );
    assert!(msg.contains(&format!("by pid {} (", holder.pid)), "{msg}");
    assert!(
        waited >= Duration::from_secs(3) && waited < WAIT,
        "{waited:?}"
    );

    holder.kill();
    m.ok(&["config", "--machine", "set", "sync.timeout_s", "120"]);
    m.create("After the crash", &[]);
    let o = m.ok(&["sync"]);
    assert!(o.stdout.contains("committed 1 change"), "{}", o.stdout);
}

// ----- atomic replace (runtime.md sections 5 and 15) -------------------------------------------

/// Every file Matyan replaces with a temp file and a rename is replaced while other handles
/// have it open, as an editor, an agent's file reader or another Matyan process would (std's
/// default share mode, which on Windows includes `FILE_SHARE_DELETE`): a view, `INDEX.md`,
/// `.generated.json`, `materialized`, `last_fetch`, the agent session file, `trusted.toml` and
/// `config.toml`. No command warns, no temp file is left, and the open handles keep reading
/// the file they opened.
#[test]
fn files_are_replaced_while_other_handles_have_them_open() {
    let lab = Lab::new();
    let remote = lab.remote("code.git");
    let m = lab.branch_project("a", lab.root.join("a"), lab.root.join("home-a"), &remote);
    let id = m.create("Original title", &[]);
    let other = m.create("Other", &[]);
    m.ok(&["sync"]);
    m.agent_ok("claude-code", "s1", &["claim", &id]);
    m.ok(&["config", "--machine", "set", "lock.timeout_s", "30"]);

    let state = branch_state_dir(&m);
    let sessions: Vec<PathBuf> = fs::read_dir(state.join("sessions"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    let files = [
        view_path(&m, &id),
        views_dir(&m).join("INDEX.md"),
        views_dir(&m).join(".generated.json"),
        state.join("materialized"),
        state.join("last_fetch"),
        sessions[0].clone(),
        m.home.join("trusted.toml"),
        m.home.join("config.toml"),
    ];
    let mut held: Vec<(PathBuf, String, File)> = files
        .iter()
        .map(|p| {
            let before = fs::read_to_string(p).unwrap();
            (p.clone(), before, File::open(p).unwrap())
        })
        .collect();

    let mut stderr = String::new();
    for o in [
        m.agent_ok("claude-code", "s1", &["update", &id, "--title", "Renamed"]),
        m.agent_ok("claude-code", "s1", &["comment", &other, "seen"]),
        m.ok(&["sync"]),
        m.ok(&["trust", "--revoke"]),
        m.ok(&["trust", "--yes"]),
        m.ok(&["config", "--machine", "set", "lock.timeout_s", "31"]),
    ] {
        stderr.push_str(&o.stderr);
    }
    assert!(!stderr.contains("warning"), "{stderr}");

    for (path, before, handle) in &mut held {
        let now = fs::read_to_string(&*path).unwrap();
        assert_ne!(&now, before, "{} was not replaced", path.display());
        assert_eq!(&read_all(handle), before, "{}", path.display());
        let dir = path.parent().unwrap();
        assert!(temp_files(dir).is_empty(), "{:?}", temp_files(dir));
    }
    let view = fs::read_to_string(view_path(&m, &id)).unwrap();
    assert!(view.contains("Renamed"), "{view}");
}

/// A view that can't be replaced (here a directory stands where the view goes; on Windows
/// also a reader without delete sharing, below) doesn't fail the write that triggered the
/// regeneration: the change is written, the CLI warns, no temp file is left behind, and the
/// view is regenerated once it can be.
#[test]
fn a_view_that_cannot_be_replaced_only_warns() {
    let w = World::new();
    let m = w.laptop();
    let id = m.create("First", &[]);
    let view = view_path(&m, &id);
    fs::remove_file(&view).unwrap();
    fs::create_dir(&view).unwrap();
    fs::write(view.join("blocker"), "x").unwrap();

    let o = m.ok(&["update", &id, "--title", "Second"]);
    assert!(
        o.stderr.contains("warning: views not regenerated"),
        "{}",
        o.stderr
    );
    assert!(
        temp_files(&views_dir(&m)).is_empty(),
        "{:?}",
        temp_files(&views_dir(&m))
    );
    assert_eq!(m.json(&["show", &id])["ticket"]["title"], "Second");

    fs::remove_dir_all(&view).unwrap();
    m.ok(&["list"]);
    let text = fs::read_to_string(&view).unwrap();
    assert!(text.contains("Second"), "{text}");
}

/// The classic Windows failure: a program that opened a view without `FILE_SHARE_DELETE`
/// (Python's `open`, .NET's `File.OpenRead`, C's `fopen`) blocks every rename over it until it
/// closes the file. The write still succeeds, the CLI warns, the old view stays intact with no
/// temp file beside it, and the next command after the reader closes regenerates it.
#[cfg(windows)]
#[test]
fn a_view_open_without_delete_sharing_is_regenerated_later() {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 0x1;

    let w = World::new();
    let m = w.laptop();
    let id = m.create("First", &[]);
    let view = view_path(&m, &id);
    let before = fs::read_to_string(&view).unwrap();
    let reader = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&view)
        .unwrap();

    let o = m.ok(&["update", &id, "--title", "Second"]);
    assert!(
        o.stderr.contains("warning: views not regenerated"),
        "{}",
        o.stderr
    );
    assert_eq!(fs::read_to_string(&view).unwrap(), before);
    assert!(
        temp_files(&views_dir(&m)).is_empty(),
        "{:?}",
        temp_files(&views_dir(&m))
    );

    drop(reader);
    m.ok(&["list"]);
    let text = fs::read_to_string(&view).unwrap();
    assert!(text.contains("Second"), "{text}");
}

// ----- long paths (runtime.md section 9.2) -----------------------------------------------------

/// A directory under `base` whose path is at least `len` characters long, made of segments of
/// at most 40 characters (every OS allows 255 per name).
fn deep_dir(base: &Path, len: usize) -> PathBuf {
    let mut p = base.to_path_buf();
    let mut i = 0;
    while p.as_os_str().len() < len {
        let room = len - p.as_os_str().len() - 1;
        let seg: String = format!("{i:02}-long-path-segment-abcdefghijklmnopqrstuvwxyz")
            .chars()
            .take(room.clamp(1, 40))
            .collect();
        p.push(seg);
        i += 1;
    }
    fs::create_dir_all(&p).unwrap();
    p
}

/// Every file under `dir`, recursively.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            out.extend(files_under(&e.path()));
        } else {
            out.push(e.path());
        }
    }
    out
}

/// The whole flow in branch mode with a local bare remote, at the given depths: `init`,
/// `create`, `update`, `comment`, `list`, `show`, views, `sync` (push), a second clone that
/// receives the ticket, changes it and syncs back, and `doctor`. Returns the longest path of a
/// change file in the data dir.
fn long_path_flow(project_len: usize, home_len: usize) -> usize {
    let lab = Lab::new();
    let remote = lab.remote("r.git");
    let a_dir = deep_dir(&lab.root.join("a"), project_len);
    let a_home = deep_dir(&lab.root.join("ha"), home_len);
    assert!(a_dir.as_os_str().len() >= project_len);
    let a = lab.branch_project("a", a_dir, a_home, &remote);

    let id = a.create("Deep", &[]);
    a.ok(&["update", &id, "--title", "Deep and renamed", "-p", "1"]);
    a.ok(&["comment", &id, "a note from far down"]);
    let list = a.json(&["list"]);
    assert_eq!(list["total"], 1, "{list}");
    assert_eq!(list["tickets"][0]["title"], "Deep and renamed");
    a.ok(&["views", "regen"]);
    let view = fs::read_to_string(view_path(&a, &id)).unwrap();
    assert!(view.contains("Deep and renamed"), "{view}");
    assert!(view.contains("a note from far down"), "{view}");
    let o = a.ok(&["sync"]);
    assert!(o.stdout.contains("pushed"), "{}", o.stdout);

    let b_dir = deep_dir(&lab.root.join("b"), project_len);
    let b_home = deep_dir(&lab.root.join("hb"), home_len);
    let b = lab.clone_project("b", b_dir, b_home, &remote);
    // The clone already has the data branch (`origin/matyan-data`), so this sync receives
    // nothing new; the ticket is there.
    let v = b.json(&["sync"]);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(
        b.json(&["show", &id])["ticket"]["title"],
        "Deep and renamed"
    );
    b.ok(&["update", &id, "-s", "in_progress"]);
    b.ok(&["sync"]);

    a.ok(&["sync"]);
    assert_eq!(a.json(&["show", &id])["ticket"]["status"], "in_progress");
    for m in [&a, &b] {
        let d = m.run(&["doctor"]);
        assert_eq!(d.code, 0, "{}\n{}", d.stdout, d.stderr);
    }

    files_under(&a.dir.join(".git").join("matyan").join("data").join("ops"))
        .iter()
        .map(|p| p.as_os_str().len())
        .max()
        .unwrap()
}

/// Paths inside the project longer than 260 characters, on every OS. The project dir itself
/// is 200 characters, so on Windows the working directory of every process (matyan, and git,
/// which Matyan runs in the work tree) is legal; but every change file (and its temp file) in
/// `<project>/.git/matyan/data/ops/<month>/` and the whole Matyan home (`MATYAN_HOME`, 300
/// characters, with `trusted.toml` and its lock) are past the limit. On Windows this needs
/// Rust's std, which turns long paths into `\\?\` paths itself, and git's
/// `core.longpaths=true`, which Matyan passes (section 9.2): P-commit hands git the absolute
/// paths of the change files (`hash-object --stdin-paths`). The SQLite index stays below 260
/// (`<project>/.git/matyan/state/index.sqlite-wal` is 235 characters here).
#[test]
fn paths_inside_a_project_longer_than_260_chars() {
    let longest = long_path_flow(200, 300);
    assert!(
        longest > 260,
        "the longest change file path is only {longest}"
    );
}

/// A project directory (and a Matyan home) longer than 260 characters, in branch mode, plus a
/// repo-mode project whose bare clone, data dir and index live under a 300-character home.
///
/// Ignored on Windows, where it is expected to fail: a working directory longer than
/// `MAX_PATH` is refused by `CreateProcessW` (`lpCurrentDirectory`) and by
/// `SetCurrentDirectoryW` in processes that are not long-path aware, and Matyan runs git inside
/// the work tree (and `git -C <manifest dir>` for discovery), as the test runs matyan there.
/// The SQLite index (`<project>/.git/matyan/state/index.sqlite`) would also be past
/// `MAX_PATH`, which SQLite's default Windows VFS is not expected to open without a `\\?\`
/// path. None of this was run on Windows yet: run it there with `--ignored` to check.
#[test]
#[cfg_attr(
    windows,
    ignore = "expected to fail: Windows refuses working directories longer than MAX_PATH"
)]
fn a_project_dir_longer_than_260_chars() {
    let longest = long_path_flow(300, 300);
    assert!(longest > 300, "{longest}");

    let lab = Lab::new();
    let data = lab.remote("tickets.git");
    let dir = deep_dir(&lab.root.join("c"), 300);
    let home = deep_dir(&lab.root.join("hc"), 300);
    let m = Machine {
        home,
        dir,
        machine: "c".into(),
        human: "c-human".into(),
    };
    let loc = format!("repo:{}#web", data.display());
    m.ok(&["init", "--data", &loc, "--prefix", "wb", "--project", "web"]);
    let id = m.create("In a deep home", &[]);
    let o = m.ok(&["sync"]);
    assert!(o.stdout.contains("committed 1 change"), "{}", o.stdout);
    let tree = lab.git(&data, &["ls-tree", "-r", "--name-only", "main"]);
    assert!(tree.contains("web/ops/"), "{tree}");
    assert_eq!(m.json(&["show", &id])["ticket"]["title"], "In a deep home");
    let repos = m.home.join("repos");
    assert!(
        files_under(&repos)
            .iter()
            .any(|p| p.ends_with("index.sqlite")),
        "the index lives under the deep home"
    );
}
