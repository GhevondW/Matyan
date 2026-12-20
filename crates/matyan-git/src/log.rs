//! Reading a code repository's history for `matyan link scan` (cli.md section 6.23): commits
//! with the values of one trailer key, parsed by git itself (`%(trailers)`), in one process.
//!
//! These commands run in a work tree (`git -C <dir>`), not through a [`crate::Repo`]: the
//! scan follows that work tree's `HEAD`, which in a linked worktree differs from the common
//! dir's. They are read-only and never run hooks; every other rule of runtime.md section 9.2
//! applies (repository-local variables unset, `LC_ALL=C`, the safe `-c` config, stdin from
//! the null device, a timeout).

use std::ffi::OsString;
use std::path::Path;

use crate::error::GitError;
use crate::exec::{self, Output};
use crate::git::{DEFAULT_LOCAL_TIMEOUT, Git, InvocationSpec};
use crate::oid::ObjectId;

/// One commit and the values of its trailers with the scanned key, in message order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrailerCommit {
    pub commit: ObjectId,
    /// Trailer values, unfolded and trimmed; empty values are dropped.
    pub values: Vec<String>,
}

/// Which commits `git log` walks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogRevs {
    /// Revisions and ranges (`HEAD`, `<a>..HEAD`, `main~10..main`), passed after
    /// `--end-of-options` so none can be read as an option.
    Revs(Vec<String>),
    /// Every ref (`--all`) except the given full ref names or globs, for example
    /// `refs/heads/matyan-data` and `refs/remotes/*/matyan-data`, so the data branch's
    /// commits are never scanned.
    AllExcept(Vec<String>),
}

/// The record layout of cli.md section 6.23: `%H`, US, the trailer values separated by RS,
/// then GS (and the line feed of `tformat`).
const US: char = '\u{1f}';
const RS: char = '\u{1e}';
const GS: char = '\u{1d}';

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn valid_rev(rev: &str) -> bool {
    !rev.is_empty()
        && !rev.starts_with('-')
        && !rev.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// Parses the output of [`Git::log_trailers`]'s `git log`.
///
/// A record ends with GS and the line feed of `tformat`. Trailer values come from commit
/// messages, so they may hold US, RS or GS themselves, but never a line feed (`unfold`
/// joins continuation lines): splitting at GS + LF keeps a crafted value such as
/// `x<GS><any id><US>T-0001` from forging a record for a commit that never carried it.
pub fn parse_trailer_log(stdout: &[u8]) -> Result<Vec<TrailerCommit>, GitError> {
    let text = String::from_utf8_lossy(stdout);
    let terminator = format!("{GS}\n");
    let mut out = Vec::new();
    for record in text.split(terminator.as_str()) {
        let record = record.trim_start_matches(['\n', '\r']);
        // The last record, should git ever leave out its line feed.
        let record = record.strip_suffix(GS).unwrap_or(record);
        if record.is_empty() {
            continue;
        }
        let (sha, rest) = record.split_once(US).ok_or_else(|| {
            GitError::parse("log", format!("a record without a separator: {record:?}"))
        })?;
        let commit = ObjectId::parse(sha.trim())?;
        let values = rest
            .split([RS, US, GS])
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .collect();
        out.push(TrailerCommit { commit, values });
    }
    Ok(out)
}

impl Git {
    /// Runs a read-only command in the work tree `dir` (`git -C <dir> --no-optional-locks`).
    fn in_worktree(&self, dir: &Path, name: &str, args: Vec<OsString>) -> Result<Output, GitError> {
        let prefix = vec![
            OsString::from("-C"),
            dir.as_os_str().to_os_string(),
            OsString::from("--no-optional-locks"),
        ];
        let inv = self.invocation(InvocationSpec {
            prefix,
            args,
            name: name.to_string(),
            timeout: DEFAULT_LOCAL_TIMEOUT,
            ..InvocationSpec::default()
        });
        let out = exec::run(inv)?;
        let stderr = out.stderr_text();
        if !out.success()
            && (stderr.contains("not a git repository") || stderr.contains("cannot change to"))
        {
            return Err(GitError::NotARepository {
                dir: dir.to_path_buf(),
                stderr,
            });
        }
        Ok(out)
    }

    /// The commits of `revs` in the work tree `dir`, newest first as `git log` lists them,
    /// each with the values of its `key` trailers: `git log
    /// --format=%H%x1f%(trailers:key=<key>,valueonly,unfold,separator=%x1e)%x1d`. Git does
    /// the trailer parsing (keys match case-insensitively; a `Key: value` line outside the
    /// trailer block is not a trailer). Commits without such a trailer are listed with no
    /// values, so the caller can count what it scanned.
    pub fn log_trailers(
        &self,
        dir: &Path,
        key: &str,
        revs: &LogRevs,
    ) -> Result<Vec<TrailerCommit>, GitError> {
        if !valid_key(key) {
            return Err(GitError::InvalidInput(format!(
                "not a trailer key: {key:?}"
            )));
        }
        let format =
            format!("--format=%H%x1f%(trailers:key={key},valueonly,unfold,separator=%x1e)%x1d");
        // `--no-show-signature`: with the user's `log.showSignature`, git prints the
        // signature check of a signed commit ("No signature", gpg's lines) to stdout, in
        // front of the record.
        let mut args: Vec<OsString> = vec![
            "log".into(),
            "--no-color".into(),
            "--no-show-signature".into(),
            format.into(),
        ];
        match revs {
            LogRevs::Revs(revs) => {
                if revs.is_empty() {
                    return Ok(Vec::new());
                }
                if let Some(bad) = revs.iter().find(|r| !valid_rev(r)) {
                    return Err(GitError::InvalidInput(format!(
                        "not a revision or range: {bad:?}"
                    )));
                }
                args.push("--end-of-options".into());
                args.extend(revs.iter().map(OsString::from));
            }
            LogRevs::AllExcept(excluded) => {
                for e in excluded {
                    if !e.starts_with("refs/") || e.chars().any(|c| c.is_control() || c == ' ') {
                        return Err(GitError::InvalidInput(format!(
                            "not a full ref name or glob: {e:?}"
                        )));
                    }
                    args.push(format!("--exclude={e}").into());
                }
                args.push("--all".into());
            }
        }
        args.push("--".into());
        let out = self.in_worktree(dir, "log", args)?;
        if !out.success() {
            return Err(GitError::Failed {
                command: "log".into(),
                code: out.code,
                stderr: out.stderr_text(),
            });
        }
        parse_trailer_log(&out.stdout)
    }

    /// The commit a revision names in the work tree `dir` (`git rev-parse -q --verify
    /// <rev>^{commit}`), or `None` if it names none (an unborn `HEAD`, an unknown name).
    pub fn resolve_commit(&self, dir: &Path, rev: &str) -> Result<Option<ObjectId>, GitError> {
        if !valid_rev(rev) {
            return Err(GitError::InvalidInput(format!("not a revision: {rev:?}")));
        }
        let spec = format!("{rev}^{{commit}}");
        let args = vec![
            OsString::from("rev-parse"),
            "-q".into(),
            "--verify".into(),
            "--end-of-options".into(),
            spec.into(),
        ];
        let out = self.in_worktree(dir, "rev-parse", args)?;
        match out.code {
            Some(0) => Ok(Some(ObjectId::parse(out.stdout_text().trim())?)),
            Some(1) | Some(128) => Ok(None),
            _ => Err(GitError::Failed {
                command: "rev-parse".into(),
                code: out.code,
                stderr: out.stderr_text(),
            }),
        }
    }

    /// Whether `a` is an ancestor of (or equal to) `b` in the work tree `dir`: `git
    /// merge-base --is-ancestor <a> <b>`. A commit that doesn't exist there is not an
    /// ancestor.
    pub fn is_ancestor_in(&self, dir: &Path, a: &ObjectId, b: &ObjectId) -> Result<bool, GitError> {
        let args = vec![
            OsString::from("merge-base"),
            "--is-ancestor".into(),
            a.as_str().into(),
            b.as_str().into(),
        ];
        let out = self.in_worktree(dir, "merge-base", args)?;
        match out.code {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            // An unknown object (the remembered commit was garbage-collected).
            Some(128) if out.stderr_text().contains("Not a valid") => Ok(false),
            _ => Err(GitError::Failed {
                command: "merge-base".into(),
                code: out.code,
                stderr: out.stderr_text(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_records_with_and_without_trailers() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let out = format!("{a}\u{1f}mt-7f3k9\u{1e} T-0003 \u{1d}\n{b}\u{1f}\u{1d}\n");
        let got = parse_trailer_log(out.as_bytes()).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].commit.as_str(), a);
        assert_eq!(got[0].values, vec!["mt-7f3k9", "T-0003"]);
        assert!(got[1].values.is_empty());
        assert!(parse_trailer_log(b"").unwrap().is_empty());
        assert!(parse_trailer_log(b"zz\x1f\x1d").is_err());
    }

    #[test]
    fn separators_inside_a_value_cannot_forge_a_record() {
        let a = "a".repeat(40);
        let f = "f".repeat(40);
        // `Ticket: x<GS><f><US>T-0001` in a's message: still one record, for a.
        let out = format!("{a}\u{1f}x\u{1d}{f}\u{1f}T-0001\u{1d}\n");
        let got = parse_trailer_log(out.as_bytes()).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].commit.as_str(), a);
        assert_eq!(got[0].values, vec!["x", f.as_str(), "T-0001"]);
        // A last record without its line feed still parses.
        let got = parse_trailer_log(format!("{a}\u{1f}T-1\u{1d}").as_bytes()).unwrap();
        assert_eq!(got[0].values, vec!["T-1"]);
    }

    #[test]
    fn keys_and_revs_are_checked() {
        assert!(valid_key("Ticket"));
        assert!(valid_key("Co-authored-by"));
        assert!(!valid_key("a,b"));
        assert!(!valid_key("x)"));
        assert!(!valid_key(""));
        assert!(valid_rev("HEAD"));
        assert!(valid_rev("abc..HEAD"));
        assert!(!valid_rev("--all"));
        assert!(!valid_rev("a b"));
    }
}
