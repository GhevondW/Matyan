//! Running one child process with captured output, optional stdin bytes and a timeout that
//! kills the child (and, on Unix in non-interactive mode, its whole process group).

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::GitError;

/// What a finished git command produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    /// The exit code; `None` if the process was killed by a signal.
    pub code: Option<i32>,
    /// Everything written to stdout.
    pub stdout: Vec<u8>,
    /// Everything written to stderr.
    pub stderr: Vec<u8>,
}

impl Output {
    /// Whether the exit code is 0.
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    /// stdout as text (lossy UTF-8).
    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// stderr as text (lossy UTF-8).
    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

/// One process to run.
pub(crate) struct Invocation {
    pub exe: PathBuf,
    pub args: Vec<OsString>,
    pub env_remove: Vec<String>,
    pub env: Vec<(OsString, OsString)>,
    pub cwd: Option<PathBuf>,
    pub stdin: Option<Vec<u8>>,
    pub timeout: Duration,
    /// Unix: run the child in its own process group, so that a timeout kills git together
    /// with ssh, credential helpers and hooks. Only used in non-interactive mode, because a
    /// background process group that reads the terminal is stopped by `SIGTTIN`.
    pub own_process_group: bool,
    /// The name used in errors (`fetch`, `update-ref`, ...).
    pub name: String,
}

/// How long to keep reading after the child exited, in case a grandchild (an ssh
/// `ControlPersist` master, a detached helper) still holds the pipes open.
const PIPE_GRACE: Duration = Duration::from_millis(1500);
/// How long a `SIGTERM`ed process group gets before `SIGKILL` (runtime.md section 9.2).
#[cfg(unix)]
const TERM_GRACE: Duration = Duration::from_secs(2);

type SharedBuf = Arc<Mutex<Vec<u8>>>;

fn take(buf: &SharedBuf) -> Vec<u8> {
    std::mem::take(&mut *buf.lock().unwrap_or_else(|e| e.into_inner()))
}

fn spawn_reader<R: Read + Send + 'static>(mut src: R, buf: SharedBuf, done: mpsc::Sender<()>) {
    thread::spawn(move || {
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            match src.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => buf
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        let _ = done.send(());
    });
}

/// Runs the invocation to completion or until its timeout.
pub(crate) fn run(inv: Invocation) -> Result<Output, GitError> {
    let mut cmd = Command::new(&inv.exe);
    cmd.args(&inv.args);
    for key in &inv.env_remove {
        cmd.env_remove(key);
    }
    for (k, v) in &inv.env {
        cmd.env(k, v);
    }
    if let Some(dir) = &inv.cwd {
        cmd.current_dir(dir);
    }
    cmd.stdin(if inv.stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    #[cfg(unix)]
    if inv.own_process_group {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = cmd.spawn().map_err(|source| GitError::Spawn {
        exe: inv.exe.clone(),
        source,
    })?;

    let (done_tx, done_rx) = mpsc::channel::<()>();
    let out_buf: SharedBuf = Arc::default();
    let err_buf: SharedBuf = Arc::default();
    let mut open_pipes = 0;
    if let Some(stdout) = child.stdout.take() {
        spawn_reader(stdout, out_buf.clone(), done_tx.clone());
        open_pipes += 1;
    }
    if let Some(stderr) = child.stderr.take() {
        spawn_reader(stderr, err_buf.clone(), done_tx.clone());
        open_pipes += 1;
    }
    drop(done_tx);
    if let (Some(input), Some(mut stdin)) = (inv.stdin, child.stdin.take()) {
        // A git that exits early closes its stdin; the write then fails with EPIPE, which
        // is fine: the exit status tells what happened.
        thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }

    let deadline = Instant::now() + inv.timeout;
    let mut status: Option<ExitStatus> = None;
    let mut exited_at: Option<Instant> = None;
    let mut timed_out = false;
    loop {
        if status.is_none() {
            match child.try_wait() {
                Ok(Some(st)) => {
                    status = Some(st);
                    exited_at = Some(Instant::now());
                }
                Ok(None) => {}
                Err(e) => {
                    kill_tree(&mut child, inv.own_process_group);
                    return Err(GitError::io(format!("waiting for git {}", inv.name), e));
                }
            }
        }
        let now = Instant::now();
        if status.is_some() {
            if open_pipes == 0 {
                break;
            }
            if exited_at.is_some_and(|t| now >= t + PIPE_GRACE) {
                break;
            }
        } else if now >= deadline {
            timed_out = true;
            status = kill_tree(&mut child, inv.own_process_group);
            // Whatever is still buffered in the pipes is read within a short grace period.
            let grace_end = Instant::now() + Duration::from_millis(500);
            while open_pipes > 0 {
                let left = grace_end.saturating_duration_since(Instant::now());
                match done_rx.recv_timeout(left) {
                    Ok(()) => open_pipes -= 1,
                    Err(_) => break,
                }
            }
            break;
        }
        if open_pipes > 0 {
            // Pipes close when git exits, so this wakes up right away in the common case.
            let slice = if status.is_some() {
                Duration::from_millis(50)
            } else {
                deadline
                    .saturating_duration_since(now)
                    .min(Duration::from_millis(50))
            };
            match done_rx.recv_timeout(slice) {
                Ok(()) => open_pipes -= 1,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => open_pipes = 0,
            }
        } else {
            // Both pipes are closed but the process has not been reaped yet.
            thread::sleep(Duration::from_millis(1));
        }
    }

    let stdout = take(&out_buf);
    let stderr = take(&err_buf);
    if timed_out {
        return Err(GitError::Timeout {
            command: inv.name,
            after: inv.timeout,
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        });
    }
    Ok(Output {
        code: status.and_then(|s| s.code()),
        stdout,
        stderr,
    })
}

/// Kills the child after a timeout and reaps it. Returns its exit status if it could be
/// collected.
fn kill_tree(child: &mut Child, own_group: bool) -> Option<ExitStatus> {
    #[cfg(unix)]
    if own_group {
        let pgid = child.id();
        signal_group(pgid, "TERM");
        let until = Instant::now() + TERM_GRACE;
        let mut status = None;
        while Instant::now() < until {
            if let Ok(Some(st)) = child.try_wait() {
                status = Some(st);
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        // Sweep up survivors (an ssh that ignored SIGTERM, a hook's children).
        signal_group(pgid, "KILL");
        if status.is_some() {
            return status;
        }
    }
    let _ = own_group;
    let _ = child.kill();
    child.wait().ok()
}

/// Sends a signal to a whole process group with the `kill` utility: Rust's standard library
/// can signal only the child itself, and this crate uses no unsafe code.
#[cfg(unix)]
fn signal_group(pgid: u32, signal: &str) {
    for exe in ["kill", "/bin/kill", "/usr/bin/kill"] {
        let res = Command::new(exe)
            .args(["-s", signal, "--", &format!("-{pgid}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if res.is_ok() {
            return;
        }
    }
}

/// Makes `path` absolute without touching the filesystem (no symlink resolution).
pub(crate) fn absolute(path: &Path) -> Result<PathBuf, GitError> {
    std::path::absolute(path).map_err(|e| GitError::io(format!("resolving {}", path.display()), e))
}
