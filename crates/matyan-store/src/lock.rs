//! Inter-process locks (runtime.md section 8).
//!
//! | Lock | Location | Wait |
//! |---|---|---|
//! | `sync.lock` | lock dir | until the running sync ends |
//! | `views.lock` | `<manifest dir>/.matyan/` | try once ([`Lock::try_acquire`]); if busy, skip |
//! | `write.lock` | lock dir | `[lock] timeout_s`, default 30 s, then [`Error::LockTimeout`] (`E_LOCKED`) |
//!
//! Take them in the order `sync.lock`, `views.lock`, `write.lock`, never another, so they can't
//! deadlock.
//!
//! **Mechanism:** std's `File::try_lock` (`flock(LOCK_EX)` on Unix, `LockFileEx` on Windows),
//! polled with a backoff from 10 to 200 ms. The lock file is created when missing and is never
//! written or deleted. The OS releases the lock when the [`Lock`] is dropped or the process dies,
//! so a crashed holder needs no stale-lock cleanup.
//!
//! **Owner record:** right after acquiring, the holder writes `<lock>.owner` as
//! `{"actor":"laptop/alice","command":"matyan sync","pid":4242,"since":"2026-12-20T10:00:01.123Z"}`,
//! and truncates it on release. It is a separate file because Windows locks are mandatory:
//! nobody else could read a locked `write.lock`. A timeout error names the owner.
//!
//! **Not reentrant:** a second `acquire` of a lock this process already holds waits for itself
//! until the timeout. The engine tracks the locks it holds.
//!
//! A busy lock is always an error, never an empty result.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result, human_duration, io_err, lock_name};
use crate::fsutil;

/// The write lock's file name (in the lock dir).
pub const WRITE_LOCK: &str = "write.lock";
/// The sync lock's file name (in the lock dir).
pub const SYNC_LOCK: &str = "sync.lock";
/// The views lock's file name (in `<manifest dir>/.matyan/`).
pub const VIEWS_LOCK: &str = "views.lock";
/// The suffix of a lock's owner record: `write.lock.owner`.
pub const OWNER_SUFFIX: &str = ".owner";
/// The default write-lock wait.
pub const DEFAULT_LOCK_TIMEOUT: Duration = Duration::from_secs(30);
/// When [`Lock::acquire_with_progress`] starts reporting the wait.
pub const WAIT_NOTICE_AFTER: Duration = Duration::from_secs(2);

const FIRST_POLL: Duration = Duration::from_millis(10);
const MAX_POLL: Duration = Duration::from_millis(200);
const NOTICE_EVERY: Duration = Duration::from_secs(1);
const MAX_COMMAND_LEN: usize = 200;

/// How to take a lock, and what to record about the holder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockOptions {
    /// How long to wait. Zero tries once.
    pub timeout: Duration,
    /// The project, named in the timeout message.
    pub project: Option<String>,
    /// The holder's command line for the owner record; `None` uses this process's arguments.
    pub command: Option<String>,
    /// The holder's actor ID for the owner record, such as `laptop/alice`.
    pub actor: Option<String>,
}

impl Default for LockOptions {
    fn default() -> Self {
        LockOptions {
            timeout: DEFAULT_LOCK_TIMEOUT,
            project: None,
            command: None,
            actor: None,
        }
    }
}

impl LockOptions {
    /// Default options with this timeout.
    pub fn with_timeout(timeout: Duration) -> Self {
        LockOptions {
            timeout,
            ..LockOptions::default()
        }
    }
}

/// Who holds a lock: the content of `<lock>.owner`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockOwner {
    pub pid: u32,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    /// When it took the lock, RFC 3339 UTC.
    pub since: String,
}

impl LockOwner {
    /// `pid 4242 (matyan sync since 10:00:01 UTC)`, as in the `E_LOCKED` message.
    pub fn describe(&self) -> String {
        let time = self
            .since
            .get(11..19)
            .map(|t| format!(" since {t} UTC"))
            .unwrap_or_default();
        let actor = self
            .actor
            .as_ref()
            .map(|a| format!(", {a}"))
            .unwrap_or_default();
        format!("pid {} ({}{time}{actor})", self.pid, self.command)
    }
}

/// A progress report while waiting (see [`Lock::acquire_with_progress`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockWait {
    /// The lock file.
    pub path: PathBuf,
    /// How long this process has waited so far.
    pub waited: Duration,
    /// The current holder, if its record could be read.
    pub owner: Option<LockOwner>,
}

impl LockWait {
    /// `waiting for the write lock (held by pid 4242, matyan sync, 3 s)`.
    pub fn message(&self) -> String {
        let held = match &self.owner {
            Some(o) => format!("held by pid {}, {}, ", o.pid, o.command),
            None => String::new(),
        };
        format!(
            "waiting for the {} lock ({held}{})",
            lock_name(&self.path),
            human_duration(&self.waited)
        )
    }
}

/// A held lock. Dropping it truncates the owner record and releases the lock.
#[derive(Debug)]
#[must_use = "the lock is released as soon as this value is dropped"]
pub struct Lock {
    file: File,
    path: PathBuf,
}

impl Lock {
    /// Takes the lock at `path`, waiting up to `options.timeout`. Creates the file (and its
    /// directory) if missing.
    pub fn acquire(path: &Path, options: &LockOptions) -> Result<Lock> {
        Self::acquire_with_progress(path, options, &mut |_| {})
    }

    /// Like [`Lock::acquire`], and calls `on_wait` once the wait passes 2 seconds and then about
    /// once a second, so a CLI can print [`LockWait::message`] to stderr.
    pub fn acquire_with_progress(
        path: &Path,
        options: &LockOptions,
        on_wait: &mut dyn FnMut(&LockWait),
    ) -> Result<Lock> {
        let file = open_lock_file(path)?;
        let start = Instant::now();
        let mut pause = FIRST_POLL;
        let mut next_notice = WAIT_NOTICE_AFTER;
        loop {
            if try_lock(&file, path)? {
                return Lock::held(file, path, options);
            }
            let waited = start.elapsed();
            if waited >= options.timeout {
                return Err(Error::LockTimeout {
                    path: path.to_path_buf(),
                    project: options.project.clone(),
                    waited,
                    owner: read_owner(path).map(Box::new),
                });
            }
            if waited >= next_notice {
                on_wait(&LockWait {
                    path: path.to_path_buf(),
                    waited,
                    owner: read_owner(path),
                });
                next_notice = waited + NOTICE_EVERY;
            }
            thread::sleep(pause.min(options.timeout - waited));
            pause = (pause * 2).min(MAX_POLL);
        }
    }

    /// Tries the lock once. `Ok(None)` if another process holds it (the `views.lock` rule).
    pub fn try_acquire(path: &Path, options: &LockOptions) -> Result<Option<Lock>> {
        let file = open_lock_file(path)?;
        if try_lock(&file, path)? {
            Lock::held(file, path, options).map(Some)
        } else {
            Ok(None)
        }
    }

    /// The lock file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Releases the lock now (the same as dropping it).
    pub fn release(self) {}

    /// Records the owner of a lock just taken.
    fn held(file: File, path: &Path, options: &LockOptions) -> Result<Lock> {
        let owner = LockOwner {
            pid: std::process::id(),
            command: options.command.clone().unwrap_or_else(current_command),
            actor: options.actor.clone(),
            since: fsutil::format_utc(fsutil::now_ms()),
        };
        let lock = Lock {
            file,
            path: path.to_path_buf(),
        };
        // If this fails, dropping `lock` releases it again.
        write_owner(&owner_path(path), &owner)?;
        Ok(lock)
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // Truncate the record before unlocking, so it never describes the next holder.
        let _ = OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(owner_path(&self.path));
        let _ = self.file.unlock();
    }
}

/// `<lock>.owner` for `<lock>`.
pub fn owner_path(lock: &Path) -> PathBuf {
    let mut name = lock.file_name().unwrap_or_default().to_os_string();
    name.push(OWNER_SUFFIX);
    fsutil::parent_dir(lock).join(name)
}

/// The recorded owner of the lock at `lock`, if the record exists and parses. The record can be
/// stale when nobody holds the lock; read it only while the lock is busy.
pub fn read_owner(lock: &Path) -> Option<LockOwner> {
    let bytes = fs::read(owner_path(lock)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn open_lock_file(path: &Path) -> Result<File> {
    fsutil::create_dir_all(fsutil::parent_dir(path))?;
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(io_err("open the lock file", path))
}

/// `true` if the lock was taken, `false` if someone else holds it.
fn try_lock(file: &File, path: &Path) -> Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(e)) => Err(io_err("lock", path)(e)),
    }
}

/// Writes the owner record in place. A reader that catches it half-written sees no owner.
fn write_owner(path: &Path, owner: &LockOwner) -> Result<()> {
    let json = serde_json::to_vec(owner).expect("a LockOwner always serializes");
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .and_then(|mut f| f.write_all(&json))
        .map_err(io_err("write the lock owner record", path))
}

/// This process's command line, shortened: `matyan sync --push`.
fn current_command() -> String {
    let mut args = std::env::args_os().map(|a| a.to_string_lossy().into_owned());
    let program = args
        .next()
        .map(|p| {
            Path::new(&p)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or(p)
        })
        .unwrap_or_else(|| "matyan".to_string());
    let mut cmd = std::iter::once(program)
        .chain(args)
        .collect::<Vec<_>>()
        .join(" ");
    if cmd.chars().count() > MAX_COMMAND_LEN {
        cmd = cmd.chars().take(MAX_COMMAND_LEN - 3).collect::<String>() + "...";
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(timeout_ms: u64) -> LockOptions {
        LockOptions {
            timeout: Duration::from_millis(timeout_ms),
            project: Some("web".into()),
            command: Some("matyan sync".into()),
            actor: Some("laptop/alice".into()),
        }
    }

    #[test]
    fn a_held_lock_times_out_naming_its_owner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(WRITE_LOCK);
        let held = Lock::acquire(&path, &opts(0)).unwrap();
        let owner = read_owner(&path).unwrap();
        assert_eq!(owner.pid, std::process::id());
        assert_eq!(owner.command, "matyan sync");
        assert_eq!(owner.actor.as_deref(), Some("laptop/alice"));

        let start = Instant::now();
        let err = Lock::acquire(&path, &opts(120)).unwrap_err();
        assert!(start.elapsed() >= Duration::from_millis(120));
        assert_eq!(err.code(), "E_LOCKED");
        let msg = err.to_string();
        assert!(
            msg.starts_with("the write lock of project web was held for "),
            "{msg}"
        );
        assert!(
            msg.contains(&format!(
                "by pid {} (matyan sync since ",
                std::process::id()
            )),
            "{msg}"
        );
        assert!(msg.contains("nothing was changed"), "{msg}");
        match err {
            Error::LockTimeout { owner, .. } => assert_eq!(owner.unwrap().command, "matyan sync"),
            other => panic!("{other}"),
        }
        drop(held);
    }

    #[test]
    fn dropping_releases_and_truncates_the_record() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(WRITE_LOCK);
        let held = Lock::acquire(&path, &opts(0)).unwrap();
        assert!(Lock::try_acquire(&path, &opts(0)).unwrap().is_none());
        drop(held);
        assert_eq!(fs::read(owner_path(&path)).unwrap(), b"");
        assert!(read_owner(&path).is_none());
        let again = Lock::acquire(&path, &opts(0)).unwrap();
        assert!(read_owner(&path).is_some());
        again.release();
        assert!(Lock::try_acquire(&path, &opts(0)).unwrap().is_some());
        // The lock file itself stays.
        assert!(path.is_file());
    }

    #[test]
    fn a_waiter_gets_the_lock_when_it_is_released() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(WRITE_LOCK);
        let held = Lock::acquire(&path, &opts(0)).unwrap();
        let p = path.clone();
        let waiter = thread::spawn(move || Lock::acquire(&p, &opts(5000)).map(|_| ()));
        thread::sleep(Duration::from_millis(100));
        drop(held);
        waiter.join().unwrap().unwrap();
    }

    #[test]
    fn write_and_sync_locks_are_independent() {
        let dir = tempfile::tempdir().unwrap();
        let sync = Lock::acquire(&dir.path().join(SYNC_LOCK), &opts(0)).unwrap();
        let write = Lock::acquire(&dir.path().join(WRITE_LOCK), &opts(0)).unwrap();
        assert!(
            Lock::try_acquire(&dir.path().join(SYNC_LOCK), &opts(0))
                .unwrap()
                .is_none()
        );
        drop(write);
        drop(sync);
    }

    #[test]
    fn missing_owner_record_still_gives_a_clear_message() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SYNC_LOCK);
        let held = Lock::acquire(&path, &opts(0)).unwrap();
        fs::remove_file(owner_path(&path)).unwrap();
        let mut options = opts(30);
        options.project = None;
        let msg = Lock::acquire(&path, &options).unwrap_err().to_string();
        assert!(msg.starts_with("the sync lock "), "{msg}");
        assert!(msg.contains("another process"), "{msg}");
        drop(held);
    }

    #[test]
    fn progress_is_reported_after_two_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(WRITE_LOCK);
        let held = Lock::acquire(&path, &opts(0)).unwrap();
        let mut reports = Vec::new();
        let err =
            Lock::acquire_with_progress(&path, &opts(3000), &mut |w| reports.push(w.message()));
        assert!(err.is_err());
        // First report after 2 s, then about once a second; none before 2 s.
        assert!((1..=2).contains(&reports.len()), "{reports:?}");
        assert!(
            reports[0].starts_with("waiting for the write lock (held by pid "),
            "{}",
            reports[0]
        );
        drop(held);
    }

    #[test]
    fn owner_paths() {
        assert_eq!(
            owner_path(Path::new("state/write.lock")),
            Path::new("state/write.lock.owner")
        );
        let o = LockOwner {
            pid: 4242,
            command: "matyan sync".into(),
            actor: None,
            since: "2026-12-20T10:00:01.123Z".into(),
        };
        assert_eq!(o.describe(), "pid 4242 (matyan sync since 10:00:01 UTC)");
    }
}
