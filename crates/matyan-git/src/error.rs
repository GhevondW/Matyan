//! Errors of the git layer. Every error that comes from a git command keeps git's stderr.

use std::path::PathBuf;
use std::time::Duration;

use crate::oid::ObjectId;
use crate::version::GitVersion;

/// An error from running git or from interpreting what it printed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GitError {
    /// The git executable could not be started (missing, not executable, ...).
    #[error("could not run git ({}): {source}", .exe.display())]
    Spawn {
        /// The executable that was tried.
        exe: PathBuf,
        /// The OS error.
        #[source]
        source: std::io::Error,
    },

    /// `git --version` reported a version below the minimum (runtime.md section 9.2).
    #[error("git 2.31 or later is required (found git {found})")]
    TooOld {
        /// The version that was found.
        found: GitVersion,
    },

    /// `git --version` printed something this crate could not parse.
    #[error("git 2.31 or later is required (could not parse `git --version`: {output:?})")]
    UnknownVersion {
        /// What git printed.
        output: String,
    },

    /// A git command exited with a status that the operation does not accept.
    #[error("git {command} failed ({}): {}", exit_text(*.code), short_stderr(.stderr))]
    Failed {
        /// The git subcommand, for example `update-ref`.
        command: String,
        /// The exit code; `None` if git was killed by a signal.
        code: Option<i32>,
        /// Everything git wrote to stderr.
        stderr: String,
    },

    /// A git command ran longer than its timeout and was killed (with its process group on
    /// Unix in non-interactive mode).
    #[error("git {command} timed out after {} s", .after.as_secs())]
    Timeout {
        /// The git subcommand.
        command: String,
        /// The timeout that ran out.
        after: Duration,
        /// What git wrote to stderr before it was killed.
        stderr: String,
    },

    /// The directory is not inside a git repository (`git rev-parse` failed).
    #[error("{} is not inside a git repository: {}", .dir.display(), short_stderr(.stderr))]
    NotARepository {
        /// The directory that was asked about.
        dir: PathBuf,
        /// git's stderr.
        stderr: String,
    },

    /// git printed something this crate did not expect.
    #[error("unexpected output from git {command}: {detail}")]
    Parse {
        /// The git subcommand.
        command: String,
        /// What was wrong.
        detail: String,
    },

    /// `cat-file --batch` reported that an object does not exist.
    #[error("object {0} is missing from the repository")]
    MissingObject(ObjectId),

    /// The caller passed an argument this crate refuses (a ref name that is not a full
    /// `refs/...` name, a path with a newline, an empty commit, ...).
    #[error("invalid argument: {0}")]
    InvalidInput(String),

    /// A union merge would change or remove op files of one side (runtime.md section 9.4,
    /// P-merge): the incoming tree is unsafe to merge, and nothing was merged.
    #[error("{0}")]
    UnsafeMerge(String),

    /// A filesystem operation of this crate failed (creating the hooks dir, renaming a
    /// clone into place, reading a file to compare, ...).
    #[error("{context}: {source}")]
    Io {
        /// What was being done.
        context: String,
        /// The OS error.
        #[source]
        source: std::io::Error,
    },
}

fn exit_text(code: Option<i32>) -> String {
    match code {
        Some(c) => format!("exit {c}"),
        None => "killed by a signal".to_string(),
    }
}

/// The stderr text shown in `Display`: trimmed, at most the last 5 lines.
fn short_stderr(stderr: &str) -> String {
    let tail = tail_lines(stderr, 5);
    if tail.is_empty() {
        "(no output)".to_string()
    } else {
        tail
    }
}

/// The last `n` non-empty lines of `text`, each trimmed at the end, joined with `\n`.
pub fn tail_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].join("\n")
}

/// Why a network git command (fetch, push, ls-remote, clone) failed, classified from git's
/// stderr as runtime.md section 10, step S3 says. It maps to the sync report's `status`
/// (`auth`, `offline`, `error`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RemoteFailure {
    /// Credentials are missing or wrong, or a prompt was needed in non-interactive mode.
    Auth,
    /// The remote could not be reached (DNS, connection, timeout).
    Offline,
    /// Anything else.
    Error,
}

impl RemoteFailure {
    /// The sync report's status word: `auth`, `offline` or `error`.
    pub fn as_str(self) -> &'static str {
        match self {
            RemoteFailure::Auth => "auth",
            RemoteFailure::Offline => "offline",
            RemoteFailure::Error => "error",
        }
    }
}

const AUTH_PATTERNS: &[&str] = &[
    "could not read Username",
    "could not read Password",
    "terminal prompts disabled",
    "Authentication failed",
    "Permission denied",
    "Host key verification failed",
];

const OFFLINE_PATTERNS: &[&str] = &[
    "Could not resolve host",
    "Failed to connect",
    "timed out",
    "Network is unreachable",
    "Connection refused",
];

/// Classifies the stderr of a failed network git command (git runs with `LC_ALL=C`, so the
/// messages are in English). Auth patterns win over offline patterns.
pub fn classify_remote_stderr(stderr: &str) -> RemoteFailure {
    if AUTH_PATTERNS.iter().any(|p| stderr.contains(p)) {
        RemoteFailure::Auth
    } else if OFFLINE_PATTERNS.iter().any(|p| stderr.contains(p)) {
        RemoteFailure::Offline
    } else {
        RemoteFailure::Error
    }
}

impl GitError {
    /// git's stderr, if this error came from a git command.
    pub fn stderr(&self) -> Option<&str> {
        match self {
            GitError::Failed { stderr, .. }
            | GitError::Timeout { stderr, .. }
            | GitError::NotARepository { stderr, .. } => Some(stderr),
            _ => None,
        }
    }

    /// The last `n` lines of git's stderr (the sync report's `git_stderr` uses 5), or an
    /// empty string.
    pub fn stderr_tail(&self, n: usize) -> String {
        self.stderr().map(|s| tail_lines(s, n)).unwrap_or_default()
    }

    /// How a failed network command should be reported: a timeout counts as `offline`; a
    /// failure is classified from stderr; anything else is `error`.
    pub fn remote_failure(&self) -> RemoteFailure {
        match self {
            GitError::Timeout { .. } => RemoteFailure::Offline,
            GitError::Failed { stderr, .. } => classify_remote_stderr(stderr),
            _ => RemoteFailure::Error,
        }
    }

    /// Whether this is a timeout.
    pub fn is_timeout(&self) -> bool {
        matches!(self, GitError::Timeout { .. })
    }

    pub(crate) fn io(context: impl Into<String>, source: std::io::Error) -> GitError {
        GitError::Io {
            context: context.into(),
            source,
        }
    }

    pub(crate) fn parse(command: &str, detail: impl Into<String>) -> GitError {
        GitError::Parse {
            command: command.to_string(),
            detail: detail.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_like_the_spec() {
        let cases = [
            (
                "fatal: could not read Username for 'https://h': terminal prompts disabled",
                RemoteFailure::Auth,
            ),
            (
                "remote: Invalid username or password.\nfatal: Authentication failed for 'x'",
                RemoteFailure::Auth,
            ),
            (
                "git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository.",
                RemoteFailure::Auth,
            ),
            ("Host key verification failed.", RemoteFailure::Auth),
            (
                "fatal: unable to access 'https://x/': Could not resolve host: x",
                RemoteFailure::Offline,
            ),
            (
                "ssh: Could not resolve hostname x: nodename nor servname provided",
                RemoteFailure::Offline,
            ),
            (
                "fatal: unable to access 'http://127.0.0.1:9/': Failed to connect to 127.0.0.1 port 9",
                RemoteFailure::Offline,
            ),
            (
                "ssh: connect to host x port 22: Operation timed out",
                RemoteFailure::Offline,
            ),
            (
                "ssh: connect to host x port 22: Network is unreachable",
                RemoteFailure::Offline,
            ),
            (
                "fatal: '/nope' does not appear to be a git repository",
                RemoteFailure::Error,
            ),
            ("", RemoteFailure::Error),
        ];
        for (stderr, want) in cases {
            assert_eq!(classify_remote_stderr(stderr), want, "{stderr}");
        }
    }

    #[test]
    fn display_keeps_stderr_tail() {
        let e = GitError::Failed {
            command: "update-ref".into(),
            code: Some(128),
            stderr: "line1\nline2\nline3\nline4\nline5\nline6\nfatal: cannot lock ref\n".into(),
        };
        let s = e.to_string();
        assert!(
            s.starts_with("git update-ref failed (exit 128): line3"),
            "{s}"
        );
        assert!(s.ends_with("fatal: cannot lock ref"), "{s}");
        assert_eq!(e.stderr_tail(1), "fatal: cannot lock ref");
        let t = GitError::Timeout {
            command: "fetch".into(),
            after: Duration::from_secs(120),
            stderr: String::new(),
        };
        assert_eq!(t.to_string(), "git fetch timed out after 120 s");
        assert_eq!(t.remote_failure(), RemoteFailure::Offline);
    }
}
