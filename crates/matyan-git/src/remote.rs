//! Network steps: fetch (S3), push (S5), `ls-remote`, the repo-mode bare clone (runtime.md
//! sections 10 and 12), and choosing the remote (section 9.2).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::error::GitError;
use crate::exec;
use crate::git::{Git, InvocationSpec};
use crate::oid::ObjectId;
use crate::repo::{
    Repo, RepoOptions, branch_ref, check_branch, check_remote, failed, prepare_hooks_dir,
    tracking_ref,
};

/// The result of [`Repo::fetch_branch`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchOutcome {
    /// The tracking ref `refs/remotes/<r>/<b>` now points at `tip`.
    Fetched {
        /// `R`, the remote's tip.
        tip: ObjectId,
        /// `R_old`, the tracking ref before the fetch.
        previous: Option<ObjectId>,
        /// `R_old` exists and is not an ancestor of `R`: the remote was force-pushed or
        /// rewritten (the `remote_rewritten` warning).
        rewritten: bool,
    },
    /// The remote has no branch `<b>` yet (`ls-remote --exit-code` exited 2): go to S5 with
    /// no `R`; the push creates the branch.
    NoRemoteBranch,
}

/// How a successful push updated the remote branch (the porcelain flag).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushKind {
    /// ` `: fast-forward.
    FastForward,
    /// `*`: the branch was created.
    Created,
    /// `=`: the remote already had this commit.
    UpToDate,
}

/// The result of [`Repo::push_branch`] when git reported on the branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PushOutcome {
    /// The remote branch now points at the pushed commit, and so does the local tracking
    /// ref (unless `tracking_updated` is false, if that local update failed).
    Pushed {
        /// How.
        kind: PushKind,
        /// Whether `refs/remotes/<r>/<b>` was updated to the pushed commit.
        tracking_updated: bool,
    },
    /// `! [rejected] (fetch first)` or `(non-fast-forward)`: another machine pushed first.
    /// Fetch, merge and push again (S5: up to `push_retries` times, with backoff).
    Behind {
        /// git's reason, `fetch first` or `non-fast-forward`.
        reason: String,
        /// git's stderr.
        stderr: String,
    },
    /// Any other `!` line, typically `[remote rejected] (<reason>)` from a server hook or a
    /// protected branch. Do not retry.
    Refused {
        /// git's reason, for example `pre-receive hook declined`.
        reason: String,
        /// git's stderr, which holds the server's `remote:` messages.
        stderr: String,
    },
}

/// The remote that branch mode syncs with (runtime.md section 9.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteChoice {
    /// The remote, or `None` (commit only).
    pub remote: Option<String>,
    /// There is no remote to choose because there are several and none is configured for
    /// the branch or named `origin`: warn.
    pub ambiguous: bool,
}

impl Repo {
    /// `git remote`: the remote names.
    pub fn remotes(&self) -> Result<Vec<String>, GitError> {
        let out = self.command(["remote"]).run()?;
        Ok(out
            .stdout_text()
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect())
    }

    /// `git remote get-url <remote>` (for the trust prompt); `None` if there is no such
    /// remote.
    pub fn remote_url(&self, remote: &str) -> Result<Option<String>, GitError> {
        check_remote(remote)?;
        let out = self.command(["remote", "get-url", "--", remote]).output()?;
        if out.success() {
            Ok(Some(out.stdout_text().trim_end().to_string()))
        } else if out.stderr_text().contains("No such remote") {
            Ok(None)
        } else {
            Err(failed("remote", &out))
        }
    }

    /// Branch mode's remote (runtime.md section 9.2): `branch.<b>.remote` if set, else
    /// `origin` if it exists, else the only remote, else none.
    pub fn choose_remote(&self, branch: &str) -> Result<RemoteChoice, GitError> {
        check_branch(branch)?;
        let remotes = self.remotes()?;
        if let Some(r) = self.config_get(&format!("branch.{branch}.remote"))?
            && !r.is_empty()
            && r != "."
        {
            return Ok(RemoteChoice {
                remote: Some(r),
                ambiguous: false,
            });
        }
        let pick = if remotes.iter().any(|r| r == "origin") {
            Some("origin".to_string())
        } else if remotes.len() == 1 {
            Some(remotes[0].clone())
        } else {
            None
        };
        Ok(RemoteChoice {
            ambiguous: pick.is_none() && remotes.len() > 1,
            remote: pick,
        })
    }

    /// The remote's default branch: `git ls-remote --symref <remote> HEAD`. `None` for an
    /// empty remote, which prints nothing. A network command.
    pub fn remote_default_branch(&self, remote: &str) -> Result<Option<String>, GitError> {
        check_remote(remote)?;
        let out = self
            .command(["ls-remote", "--symref", "--", remote, "HEAD"])
            .network()
            .run()?;
        match parse_symref_head(&out.stdout_text()) {
            // The remote chooses the name; the engine puts it into `symbolic-ref HEAD`.
            Some(b) if check_branch(&b).is_err() => Err(GitError::parse(
                "ls-remote",
                format!("the remote's default branch {b:?} is not a branch name"),
            )),
            other => Ok(other),
        }
    }

    /// Whether the remote has `refs/heads/<b>`: `git ls-remote --exit-code --heads <r>
    /// refs/heads/<b>` (exit 0 yes, 2 no). A network command.
    pub fn remote_has_branch(&self, remote: &str, branch: &str) -> Result<bool, GitError> {
        check_remote(remote)?;
        check_branch(branch)?;
        let b = branch_ref(branch);
        let out = self
            .command(["ls-remote", "--exit-code", "--heads", "--", remote, &b])
            .network()
            .output()?;
        match out.code {
            Some(0) => Ok(true),
            Some(2) => Ok(false),
            _ => Err(failed("ls-remote", &out)),
        }
    }

    /// Sync step S3 (runtime.md section 10): records `R_old`, then `git fetch --quiet
    /// --no-tags --no-recurse-submodules --no-write-fetch-head <r>
    /// +refs/heads/<b>:refs/remotes/<r>/<b>` (by ref name, never by object ID).
    ///
    /// - On success: [`FetchOutcome::Fetched`] with `R`, `R_old` and the rewrite check.
    /// - On failure, `ls-remote --exit-code` tells whether the branch is missing
    ///   ([`FetchOutcome::NoRemoteBranch`]). Otherwise the fetch's error is returned; use
    ///   [`GitError::remote_failure`] to classify it (`auth`, `offline`, `error`).
    /// - `cannot lock ref` (the user's own fetch running at the same time) is retried once
    ///   after 1 s (runtime.md section 17).
    ///
    /// Writing `last_fetch` is the caller's. No lock is needed.
    pub fn fetch_branch(&self, remote: &str, branch: &str) -> Result<FetchOutcome, GitError> {
        check_remote(remote)?;
        check_branch(branch)?;
        let tracking = tracking_ref(remote, branch);
        let previous = self.resolve_ref(&tracking)?;
        let refspec = format!("+{}:{}", branch_ref(branch), tracking);
        let fetch = || {
            self.command([
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-recurse-submodules",
                "--no-write-fetch-head",
                "--",
                remote,
                &refspec,
            ])
            .network()
            .output()
        };
        let mut out = fetch()?;
        if !out.success() && out.stderr_text().contains("cannot lock ref") {
            std::thread::sleep(Duration::from_secs(1));
            out = fetch()?;
        }
        if !out.success() {
            let err = failed("fetch", &out);
            return match self.remote_has_branch(remote, branch) {
                Ok(false) => Ok(FetchOutcome::NoRemoteBranch),
                _ => Err(err),
            };
        }
        let tip = self
            .resolve_ref(&tracking)?
            .ok_or_else(|| GitError::parse("fetch", format!("{tracking} missing after fetch")))?;
        let rewritten = match &previous {
            Some(old) if *old != tip => !self.is_ancestor(old, &tip)?,
            _ => false,
        };
        Ok(FetchOutcome::Fetched {
            tip,
            previous,
            rewritten,
        })
    }

    /// Sync step S5 (runtime.md section 10): `git push --porcelain --no-verify --no-signed
    /// <r> <commit>:refs/heads/<b>`, and the porcelain line for `refs/heads/<b>` decides the
    /// outcome. After a success the tracking ref is set to `commit`, because push does not
    /// update it with a narrow fetch refspec.
    ///
    /// With no such line and a non-zero exit, returns the error; classify it with
    /// [`GitError::remote_failure`]. No lock is needed.
    pub fn push_branch(
        &self,
        remote: &str,
        commit: &ObjectId,
        branch: &str,
    ) -> Result<PushOutcome, GitError> {
        check_remote(remote)?;
        check_branch(branch)?;
        let dest = branch_ref(branch);
        let refspec = format!("{commit}:{dest}");
        let out = self
            .command([
                "push",
                "--porcelain",
                "--no-verify",
                "--no-signed",
                "--",
                remote,
                &refspec,
            ])
            .network()
            .output()?;
        let stderr = out.stderr_text();
        let Some(line) = parse_push_porcelain(&out.stdout_text(), &dest) else {
            if out.success() {
                return Err(GitError::parse(
                    "push",
                    format!("no porcelain line for {dest}"),
                ));
            }
            return Err(failed("push", &out));
        };
        match line.flag {
            ' ' | '*' | '=' | '+' => {
                let kind = match line.flag {
                    '*' => PushKind::Created,
                    '=' => PushKind::UpToDate,
                    _ => PushKind::FastForward,
                };
                let tracking_updated = self
                    .set_ref(&tracking_ref(remote, branch), commit, "matyan: push")
                    .is_ok();
                Ok(PushOutcome::Pushed {
                    kind,
                    tracking_updated,
                })
            }
            _ => {
                let behind = line.summary.starts_with("[rejected]")
                    && (line.reason == "fetch first" || line.reason == "non-fast-forward");
                if behind {
                    Ok(PushOutcome::Behind {
                        reason: line.reason,
                        stderr,
                    })
                } else {
                    let reason = if line.reason.is_empty() {
                        line.summary
                    } else {
                        line.reason
                    };
                    Ok(PushOutcome::Refused { reason, stderr })
                }
            }
        }
    }
}

impl Git {
    /// Repo mode's clone (runtime.md section 12, step 2): `git clone --bare --quiet <url>
    /// <dest>.tmp-<random>`, then a rename to `dest`. The clone keeps the remote's object
    /// format and default branch (for an empty remote, the local `init.defaultBranch`).
    /// `dest` must not exist. Returns the opened repo; the caller then reads
    /// [`Repo::head_branch`] and runs [`Repo::fetch_branch`] once, which creates the
    /// tracking ref (the "fetch refspec setup": every fetch passes its refspec explicitly,
    /// so nothing is written to the clone's config).
    ///
    /// The caller holds the data repo's `write.lock`. On a failure the temp dir is removed
    /// and git's error returned; classify it with [`GitError::remote_failure`].
    pub fn clone_bare(&self, url: &str, dest: &Path, opts: RepoOptions) -> Result<Repo, GitError> {
        // The URL comes from a manifest, which is untrusted (runtime.md section 9.2): one
        // starting with `-` is refused even though it is passed after `--`.
        if url.is_empty() || url.starts_with('-') || url.contains(['\n', '\r', '\0']) {
            return Err(GitError::InvalidInput(format!("bad url {url:?}")));
        }
        let dest = exec::absolute(dest)?;
        if dest.exists() {
            return Err(GitError::InvalidInput(format!(
                "{} already exists",
                dest.display()
            )));
        }
        let parent = dest
            .parent()
            .ok_or_else(|| GitError::InvalidInput(format!("{} has no parent", dest.display())))?
            .to_path_buf();
        std::fs::create_dir_all(&parent)
            .map_err(|e| GitError::io(format!("creating {}", parent.display()), e))?;
        // The clone itself runs the `reference-transaction` hook, so the hooks dir must be
        // empty now, not only when `Repo::open` checks it afterwards.
        let hooks_dir = exec::absolute(&opts.hooks_dir)?;
        prepare_hooks_dir(&hooks_dir)?;
        let tmp = temp_sibling(&dest);
        let mut hooks = OsString::from("core.hooksPath=");
        hooks.push(&hooks_dir);
        let mut env: Vec<(OsString, OsString)> = Vec::new();
        if !opts.interactive {
            env.push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
            env.push(("GCM_INTERACTIVE".into(), "never".into()));
            if self.env_value("GIT_SSH_COMMAND").is_none()
                && self.env_value("GIT_SSH").is_none()
                && !self.global_ssh_command(&parent)?
            {
                env.push(("GIT_SSH_COMMAND".into(), "ssh -o BatchMode=yes".into()));
            }
        }
        let args: Vec<OsString> = vec![
            "clone".into(),
            "--bare".into(),
            "--quiet".into(),
            "--".into(),
            url.into(),
            tmp.clone().into_os_string(),
        ];
        let inv = self.invocation(InvocationSpec {
            prefix: Vec::new(),
            extra_config: vec!["-c".into(), hooks],
            args,
            env,
            cwd: Some(parent),
            stdin: None,
            timeout: opts.network_timeout,
            own_process_group: !opts.interactive,
            name: "clone".into(),
        });
        let res = exec::run(inv);
        let out = match res {
            Ok(out) if out.success() => out,
            Ok(out) => {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err(failed("clone", &out));
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err(e);
            }
        };
        drop(out);
        if let Err(e) = std::fs::rename(&tmp, &dest) {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(GitError::io(
                format!("renaming {} to {}", tmp.display(), dest.display()),
                e,
            ));
        }
        Repo::open(self, &dest, opts)
    }

    /// Whether `core.sshCommand` is set in the global or system config (run in `cwd`, the
    /// clone's parent directory, which is not a repository).
    fn global_ssh_command(&self, cwd: &Path) -> Result<bool, GitError> {
        let inv = self.invocation(InvocationSpec {
            args: ["config", "--get", "core.sshCommand"]
                .iter()
                .map(OsString::from)
                .collect(),
            cwd: Some(cwd.to_path_buf()),
            timeout: crate::git::DEFAULT_LOCAL_TIMEOUT,
            name: "config".into(),
            ..InvocationSpec::default()
        });
        let out = exec::run(inv)?;
        Ok(out.success() && !out.stdout_text().trim().is_empty())
    }
}

/// `<dest>.tmp-<random>` next to `dest`.
fn temp_sibling(dest: &Path) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".tmp-{}-{nanos:08x}", std::process::id()));
    dest.with_file_name(name)
}

/// The default branch from `ls-remote --symref <r> HEAD`: `ref: refs/heads/main TAB HEAD`.
fn parse_symref_head(out: &str) -> Option<String> {
    out.lines().find_map(|l| {
        let rest = l.strip_prefix("ref: ")?;
        let (target, name) = rest.split_once('\t')?;
        if name.trim() != "HEAD" {
            return None;
        }
        target.strip_prefix("refs/heads/").map(str::to_string)
    })
}

/// One `push --porcelain` line: `<flag> TAB <from>:<to> TAB <summary> [(<reason>)]`.
#[derive(Debug, PartialEq, Eq)]
struct PorcelainLine {
    flag: char,
    summary: String,
    reason: String,
}

fn parse_push_porcelain(stdout: &str, dest: &str) -> Option<PorcelainLine> {
    for line in stdout.lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(flag), Some(refs), Some(summary)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let mut flag_chars = flag.chars();
        let (Some(flag), None) = (flag_chars.next(), flag_chars.next()) else {
            continue;
        };
        let Some((_, to)) = refs.rsplit_once(':') else {
            continue;
        };
        if to != dest {
            continue;
        }
        let summary = summary.trim();
        let (head, reason) = match summary.find(" (") {
            Some(i) if summary.ends_with(')') => (
                summary[..i].to_string(),
                summary[i + 2..summary.len() - 1].to_string(),
            ),
            _ => (summary.to_string(), String::new()),
        };
        return Some(PorcelainLine {
            flag,
            summary: head,
            reason,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_porcelain_lines() {
        let d = "refs/heads/matyan-data";
        let cases = [
            (
                "To /r.git\n*\tabc:refs/heads/matyan-data\t[new branch]\nDone\n",
                '*',
                "[new branch]",
                "",
            ),
            (
                "To /r.git\n \tabc:refs/heads/matyan-data\t74d5de2..137a73f\nDone\n",
                ' ',
                "74d5de2..137a73f",
                "",
            ),
            (
                "=\tabc:refs/heads/matyan-data\t[up to date]\n",
                '=',
                "[up to date]",
                "",
            ),
            (
                "!\tabc:refs/heads/matyan-data\t[rejected] (fetch first)\n",
                '!',
                "[rejected]",
                "fetch first",
            ),
            (
                "!\tabc:refs/heads/matyan-data\t[rejected] (non-fast-forward)\n",
                '!',
                "[rejected]",
                "non-fast-forward",
            ),
            (
                "!\tabc:refs/heads/matyan-data\t[remote rejected] (pre-receive hook declined)\n",
                '!',
                "[remote rejected]",
                "pre-receive hook declined",
            ),
        ];
        for (out, flag, summary, reason) in cases {
            let l = parse_push_porcelain(out, d).unwrap();
            assert_eq!(
                l,
                PorcelainLine {
                    flag,
                    summary: summary.into(),
                    reason: reason.into()
                }
            );
        }
        assert_eq!(
            parse_push_porcelain("*\tabc:refs/heads/other\t[new branch]\n", d),
            None
        );
        assert_eq!(parse_push_porcelain("To x\nDone\n", d), None);
    }

    #[test]
    fn parses_symref() {
        assert_eq!(
            parse_symref_head("ref: refs/heads/main\tHEAD\nabc\tHEAD\n"),
            Some("main".into())
        );
        assert_eq!(parse_symref_head(""), None);
    }
}
