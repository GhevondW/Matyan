//! Platform behavior that only shows between processes, on every OS CI runs (Linux, macOS and
//! Windows): the three locks of runtime.md section 8, crash release (section 16), and atomic
//! replacement of files that other handles hold open (section 5, step 8; section 15).
//!
//! The other processes are this test binary started again (`helper_process` with
//! `MATYAN_PLATFORM_ROLE` set). They talk to the test over pipes: a helper prints `@@<word>`
//! lines on stdout and reads its orders from stdin, so nothing here waits on a sleep. Every wait
//! has a generous timeout ([`WAIT`]).
//!
//! Windows notes: `LockFileEx` locks are released by the OS when the holder's handle closes or
//! the process ends, but Microsoft documents that the release after a process ends may take a
//! moment, so a lock is retaken with a waiting [`Lock::acquire`], as Matyan itself does, never
//! with a single try right after the holder exits.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use matyan_core::model::{Actor, ActorKind, Change, Op};
use matyan_core::validate::encode_valid;
use matyan_core::{Hlc, TicketId};
use matyan_store::Lock;
use matyan_store::changes;
use matyan_store::fsutil;
use matyan_store::lock::{self, LockOptions, SYNC_LOCK, VIEWS_LOCK, WRITE_LOCK};

/// What a helper process does; unset in the test process itself.
const ROLE: &str = "MATYAN_PLATFORM_ROLE";
/// The path the helper works on.
const ARG: &str = "MATYAN_PLATFORM_ARG";
/// The longest any step waits for another process.
const WAIT: Duration = Duration::from_secs(60);
/// The command the helpers record in the owner file.
const HELPER_COMMAND: &str = "platform-helper";

fn opts(timeout: Duration) -> LockOptions {
    LockOptions {
        timeout,
        project: Some("demo".into()),
        command: Some(HELPER_COMMAND.into()),
        actor: Some("laptop/helper".into()),
    }
}

// ----- the helper process --------------------------------------------------------------------

/// Not a test of its own: the body of the helper processes. It returns at once when the test
/// harness runs it normally.
#[test]
fn helper_process() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    let arg = PathBuf::from(std::env::var_os(ARG).expect("the helper's path"));
    match role.as_str() {
        // Take the lock, say so, and keep it until stdin closes (or the test kills us).
        "hold" => {
            let held = Lock::acquire(&arg, &opts(Duration::ZERO)).expect("the lock is free");
            say(&format!("ready {}", std::process::id()));
            wait_for_eof();
            drop(held);
        }
        // Find the lock busy, then wait for it.
        "wait" => {
            let first = Lock::try_acquire(&arg, &opts(Duration::ZERO)).unwrap();
            assert!(first.is_none(), "the test holds the lock");
            say("busy");
            let held = Lock::acquire(&arg, &opts(WAIT)).expect("the lock is released");
            say("acquired");
            drop(held);
        }
        // Write the shared change into the project dir `arg`, under its write lock, when told.
        "write-change" => {
            let (rel, bytes) = shared_change();
            say("ready");
            read_line();
            let held = Lock::acquire(&arg.join(WRITE_LOCK), &opts(WAIT)).unwrap();
            let outcome = changes::write_change(&arg, &rel, &bytes);
            drop(held);
            match outcome {
                Ok(o) => say(&format!("outcome {o:?}")),
                Err(e) => say(&format!("error {e}")),
            }
        }
        other => panic!("unknown helper role {other}"),
    }
    // Skip the harness's summary; the test reads only `@@` lines anyway.
    std::process::exit(0);
}

fn say(msg: &str) {
    let mut out = std::io::stdout().lock();
    writeln!(out, "@@{msg}").unwrap();
    out.flush().unwrap();
}

fn wait_for_eof() {
    let mut sink = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut sink);
}

fn read_line() -> String {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    line
}

/// One change file, the same bytes in every process (content-addressed: same bytes, same name).
fn shared_change() -> (String, Vec<u8>) {
    let c = Change {
        v: 1,
        hlc: Hlc::new(1_797_724_800_000, 0),
        replica: "k3m9x2q7pa".parse().unwrap(),
        actor: Actor {
            kind: ActorKind::Human,
            name: "alice".into(),
            machine: "laptop".into(),
            model: None,
            session: None,
            extra: Default::default(),
        },
        seen: Default::default(),
        ops: vec![Op::Create {
            ticket: TicketId::parse("mt-7f3k9").unwrap(),
        }],
        extra: Default::default(),
    };
    let (rel, bytes, _) = encode_valid(&c).unwrap();
    (rel, bytes)
}

/// A helper process seen from the test.
struct Helper {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
}

impl Helper {
    fn start(role: &str, arg: &Path) -> Helper {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "helper_process",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(ROLE, role)
            .env(ARG, arg)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("the test binary starts again");
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                // The harness prints `test helper_process ... ` before the first message.
                if let Some(at) = line.find("@@")
                    && tx.send(line[at + 2..].trim_end().to_string()).is_err()
                {
                    break;
                }
            }
        });
        Helper {
            stdin: child.stdin.take(),
            child,
            lines: rx,
        }
    }

    /// Waits for the helper's next message, which must start with `word`; returns the rest.
    fn expect(&self, word: &str) -> String {
        let msg = self
            .lines
            .recv_timeout(WAIT)
            .unwrap_or_else(|e| panic!("the helper never said `{word}` ({e})"));
        let (w, rest) = msg.split_once(' ').unwrap_or((&msg, ""));
        assert_eq!(w, word, "helper said `{msg}`");
        rest.to_string()
    }

    fn send(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().expect("stdin still open");
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
    }

    /// Closes the helper's stdin and waits for it to exit on its own.
    fn finish(mut self) -> ExitStatus {
        drop(self.stdin.take());
        self.child.wait().unwrap()
    }

    /// Kills the helper the hard way (`SIGKILL`, `TerminateProcess`): no destructor runs.
    fn kill(mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ----- locks (runtime.md section 8) ------------------------------------------------------------

/// A lock another process holds is busy here: a single try fails (the `views.lock` rule), a
/// bounded wait ends in `E_LOCKED` naming the holder from its owner record, which stays
/// readable while the lock is held (Windows locks are mandatory, hence the separate file). When
/// the holder exits, the lock is free again.
#[test]
fn each_lock_is_exclusive_between_processes() {
    for name in [WRITE_LOCK, SYNC_LOCK, VIEWS_LOCK] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        let holder = Helper::start("hold", &path);
        let pid: u32 = holder.expect("ready").parse().unwrap();
        assert_eq!(pid, holder.child.id());

        assert!(
            Lock::try_acquire(&path, &opts(Duration::ZERO))
                .unwrap()
                .is_none(),
            "{name} is held by pid {pid}"
        );
        let start = Instant::now();
        let err = Lock::acquire(&path, &opts(Duration::from_millis(300))).unwrap_err();
        assert!(start.elapsed() >= Duration::from_millis(300), "{name}");
        assert_eq!(err.code(), "E_LOCKED", "{name}");
        let msg = err.to_string();
        let lock_word = name.trim_end_matches(".lock");
        assert!(
            msg.starts_with(&format!(
                "the {lock_word} lock of project demo was held for "
            )),
            "{msg}"
        );
        assert!(
            msg.contains(&format!("by pid {pid} ({HELPER_COMMAND} since ")),
            "{msg}"
        );
        let owner = lock::read_owner(&path).expect("the owner record is readable");
        assert_eq!(owner.pid, pid);
        assert_eq!(owner.command, HELPER_COMMAND);

        assert!(holder.finish().success(), "{name}");
        let mine = Lock::acquire(&path, &opts(WAIT)).unwrap();
        assert_eq!(lock::read_owner(&path).unwrap().pid, std::process::id());
        drop(mine);
        // The lock file stays; only the record is truncated.
        assert!(path.is_file());
        assert_eq!(fs::read(lock::owner_path(&path)).unwrap(), b"");
    }
}

/// A holder killed without any cleanup (section 16, "Any crash: locks held: released by the
/// OS") leaves its owner record behind, naming a dead process, and no stale lock: the next
/// process takes the lock without any stale-lock logic and replaces the record.
#[test]
fn a_killed_holder_leaves_no_stale_lock() {
    for name in [WRITE_LOCK, SYNC_LOCK, VIEWS_LOCK] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        let holder = Helper::start("hold", &path);
        let pid: u32 = holder.expect("ready").parse().unwrap();
        holder.kill();

        assert_eq!(
            lock::read_owner(&path).map(|o| o.pid),
            Some(pid),
            "{name}: a killed holder can't truncate its record"
        );
        let mine = Lock::acquire(&path, &opts(WAIT)).expect("the OS released the lock");
        let owner = lock::read_owner(&path).unwrap();
        assert_eq!(owner.pid, std::process::id(), "{name}");
        drop(mine);
        assert!(
            Lock::try_acquire(&path, &opts(Duration::ZERO))
                .unwrap()
                .is_some(),
            "{name}"
        );
    }
}

/// A process that finds the lock busy waits (the write and sync rule) and gets it as soon as
/// the holder, here this test process, releases it.
#[test]
fn a_waiting_process_gets_the_lock_when_it_is_released() {
    for name in [WRITE_LOCK, SYNC_LOCK] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        let mine = Lock::acquire(&path, &opts(Duration::ZERO)).unwrap();
        let waiter = Helper::start("wait", &path);
        waiter.expect("busy");
        drop(mine);
        waiter.expect("acquired");
        assert!(waiter.finish().success(), "{name}");
    }
}

// ----- atomic replace (runtime.md section 5, step 8) -------------------------------------------

/// `fsutil::write_atomic` (temp file, `sync_all`, rename; on Windows `MoveFileExW` and then
/// `FileRenameInfoEx` with POSIX semantics) replaces a file that other handles have open, for
/// reading and for writing, as programs that use the default share mode keep them (Rust's std,
/// Node, Git for Windows). Those handles keep reading the file they opened. Every file Matyan
/// replaces this way: `config.toml`, `trusted.toml`, `replica.json`, `.matyan.toml`,
/// `materialized`, `last_fetch`, `link-scan.json`.
#[test]
fn write_atomic_replaces_a_file_that_other_handles_have_open() {
    let dir = tempfile::tempdir().unwrap();
    for name in [
        "config.toml",
        "trusted.toml",
        "replica.json",
        ".matyan.toml",
        "materialized",
        "last_fetch",
        "link-scan.json",
    ] {
        let path = dir.path().join(name);
        fsutil::write_atomic(&path, b"old").unwrap();
        let mut reader = File::open(&path).unwrap();
        let mut editor = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();

        fsutil::write_atomic(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new", "{name}");
        assert!(!fsutil::temp_path_for(&path).exists(), "{name}");
        let mut seen = String::new();
        reader.read_to_string(&mut seen).unwrap();
        assert_eq!(seen, "old", "{name}: the reader keeps its file");

        // Again, while both handles are still open.
        fsutil::write_atomic(&path, b"newer").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"newer", "{name}");
        let mut seen = String::new();
        editor.read_to_string(&mut seen).unwrap();
        assert_eq!(seen, "old", "{name}: the editor keeps its file");
        drop((reader, editor));
    }
}

/// The classic Windows failure: a reader that opened the file without `FILE_SHARE_DELETE`
/// (Python's `open`, .NET's `File.OpenRead`, the C runtime's `fopen`) blocks every rename over
/// it. The replace fails cleanly: an error, the old bytes intact, no temp file left, and the
/// next try after the reader closes succeeds. (On Unix there is no such share mode.)
#[cfg(windows)]
#[test]
fn a_reader_that_denies_delete_sharing_blocks_the_replace_cleanly() {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 0x1;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fsutil::write_atomic(&path, b"old").unwrap();
    let reader = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&path)
        .unwrap();
    let err = fsutil::write_atomic(&path, b"new").unwrap_err();
    assert!(err.to_string().contains("rename a temp file to"), "{err}");
    assert_eq!(fs::read(&path).unwrap(), b"old");
    assert!(!fsutil::temp_path_for(&path).exists());
    drop(reader);
    fsutil::write_atomic(&path, b"new").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"new");
}

/// Several processes write the same content-addressed change file at once, each under the
/// project's write lock as the write path does (section 5). Exactly one writes it; the others
/// find identical bytes and succeed without writing (`AlreadyPresent`). The file is valid, and
/// no temp file is left. A handle that has the file open the whole time doesn't disturb them.
///
/// The lock is load-bearing: all writers use the one temp name `.<name>.tmp`, and the "remove a
/// stale temp file and retry once" rule is only right when no other writer can own it. Without
/// the lock the losing writers fail (`EEXIST` on the temp file, `ENOENT` on its removal or on
/// the rename), and one writer can rename another's half-written temp file into place.
/// `write_change` documents "call it under the write lock", and every caller does.
#[test]
fn concurrent_writers_of_one_change_file() {
    const WRITERS: usize = 4;
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path();
    let mut writers: Vec<Helper> = (0..WRITERS)
        .map(|_| Helper::start("write-change", project))
        .collect();
    for w in &writers {
        w.expect("ready");
    }
    // Every writer is waiting for this line: they start together.
    for w in &mut writers {
        w.send("go");
    }
    let mut outcomes: Vec<String> = writers.iter().map(|w| w.expect("outcome")).collect();
    outcomes.sort();
    let mut want = vec!["AlreadyPresent".to_string(); WRITERS - 1];
    want.push("Written".to_string());
    want.sort();
    assert_eq!(outcomes, want);
    for w in writers {
        assert!(w.finish().success());
    }

    let (rel, bytes) = shared_change();
    let path = fsutil::join_rel(project, &rel);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let scan = changes::validate_all(project).unwrap();
    assert!(scan.is_clean(), "{:?}", scan.invalid);
    assert_eq!(scan.changes.len(), 1);
    assert!(scan.temp_files.is_empty(), "{:?}", scan.temp_files);

    // With the file open elsewhere, writing it again is still a successful no-op.
    let held_open = File::open(&path).unwrap();
    let mut again = Helper::start("write-change", project);
    again.expect("ready");
    again.send("go");
    assert_eq!(again.expect("outcome"), "AlreadyPresent");
    assert!(again.finish().success());
    drop(held_open);
}
