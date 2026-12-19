//! What `matyan status` needs from git (runtime.md section 11). The `last_fetch` file and
//! the `pending` count are the engine's.

use crate::error::GitError;
use crate::oid::ObjectId;
use crate::repo::{Repo, branch_ref, check_branch, check_remote, failed, tracking_ref};

/// The git side of the status (runtime.md section 11), as of the last fetch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchStatus {
    /// The tip of `refs/heads/<b>`, if it exists.
    pub tip: Option<ObjectId>,
    /// The tip of `refs/remotes/<r>/<b>` (`T`), if there is a remote and the ref exists.
    pub tracking: Option<ObjectId>,
    /// Commits on the tip that `T` lacks.
    pub ahead: u64,
    /// Commits on `T` that the tip lacks.
    pub behind: u64,
    /// Op-path files added on the tip relative to `T`; every op file of the tip when
    /// there is no `T`.
    pub unpushed: usize,
    /// Op-path files added on `T` relative to the tip.
    pub incoming: usize,
}

impl Repo {
    /// `git rev-list --left-right --count <a>...<b>`: (commits only on `a`, commits only on
    /// `b`). Run with `--no-optional-locks`.
    pub fn ahead_behind(&self, a: &ObjectId, b: &ObjectId) -> Result<(u64, u64), GitError> {
        let range = format!("{a}...{b}");
        let out = self
            .command(["rev-list", "--left-right", "--count", &range])
            .read_only()
            .run()?;
        let text = out.stdout_text();
        let mut parts = text.split_whitespace().map(str::parse::<u64>);
        match (parts.next(), parts.next()) {
            (Some(Ok(l)), Some(Ok(r))) => Ok((l, r)),
            _ => Err(GitError::parse(
                "rev-list",
                format!("expected two counts, got {text:?}"),
            )),
        }
    }

    /// `git rev-list --count <commit>`.
    pub fn count_commits(&self, commit: &ObjectId) -> Result<u64, GitError> {
        let out = self
            .command(["rev-list", "--count", commit.as_str()])
            .read_only()
            .output()?;
        if !out.success() {
            return Err(failed("rev-list", &out));
        }
        out.stdout_text()
            .trim()
            .parse()
            .map_err(|_| GitError::parse("rev-list", "expected a count"))
    }

    /// The status of the data branch against its tracking ref, from one `for-each-ref`
    /// and, when the refs exist, `rev-list` and two `diff-tree` runs (all read-only). The
    /// engine caches the result per (`tip`, `tracking`) pair.
    pub fn branch_status(
        &self,
        branch: &str,
        remote: Option<&str>,
    ) -> Result<BranchStatus, GitError> {
        check_branch(branch)?;
        let b = branch_ref(branch);
        let t = match remote {
            Some(r) => {
                check_remote(r)?;
                Some(tracking_ref(r, branch))
            }
            None => None,
        };
        let mut names = vec![b.as_str()];
        if let Some(t) = &t {
            names.push(t);
        }
        let refs = self.read_refs(&names)?;
        let tip = refs.get(&b).cloned();
        let tracking = t.as_ref().and_then(|t| refs.get(t).cloned());
        let mut st = BranchStatus {
            tip: tip.clone(),
            tracking: tracking.clone(),
            ahead: 0,
            behind: 0,
            unpushed: 0,
            incoming: 0,
        };
        match (&tip, &tracking) {
            (Some(h), Some(t)) => {
                if h != t {
                    let (a, b) = self.ahead_behind(h, t)?;
                    st.ahead = a;
                    st.behind = b;
                    st.unpushed = self.op_additions(Some(t), h)?.len();
                    st.incoming = self.op_additions(Some(h), t)?.len();
                }
            }
            (Some(h), None) => {
                st.ahead = self.count_commits(h)?;
                st.unpushed = self.op_additions(None, h)?.len();
            }
            (None, Some(t)) => {
                st.behind = self.count_commits(t)?;
                st.incoming = self.op_additions(None, t)?.len();
            }
            (None, None) => {}
        }
        Ok(st)
    }
}
