//! The data branch in branch mode: creating it without touching `HEAD`, the index or any
//! worktree (runtime.md sections 9.1 and 12), and the S0 check that nobody checked it out.

use std::path::PathBuf;

use crate::error::GitError;
use crate::index::CommitOutcome;
use crate::oid::{self, ObjectId};
use crate::paths::{ATTRIBUTES_CONTENT, ATTRIBUTES_FILE};
use crate::repo::{RefUpdate, Repo, branch_ref, check_branch, check_remote, tracking_ref};

/// Where [`Repo::ensure_data_branch`] got the branch from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchSource {
    /// `refs/heads/<b>` already existed.
    Existing,
    /// It was created from `refs/remotes/<r>/<b>` (a normal clone of a repo whose data
    /// branch was pushed).
    FromRemote,
    /// It was created as a new root commit holding `.gitattributes` (a new project, or a
    /// single-branch or shallow clone; its first sync merges unrelated histories).
    Created,
}

/// The data branch after [`Repo::ensure_data_branch`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataBranch {
    /// The tip of `refs/heads/<b>`.
    pub tip: ObjectId,
    /// Where it came from.
    pub source: BranchSource,
}

impl Repo {
    /// runtime.md section 12, `matyan init` step 3 and "Opening a fresh clone": if
    /// `refs/heads/<b>` exists, use it; else if `refs/remotes/<remote>/<b>` exists, create
    /// the branch there (`update-ref B <id> ""`); else create the root commit
    /// ([`Repo::create_root_commit`]). Every creation is create-only, so when another
    /// process wins the race this returns its branch as [`BranchSource::Existing`].
    ///
    /// Only `refs/heads/<b>` changes. The caller holds `write.lock`.
    pub fn ensure_data_branch(
        &self,
        branch: &str,
        remote: Option<&str>,
        root_message: &str,
    ) -> Result<DataBranch, GitError> {
        check_branch(branch)?;
        let b = branch_ref(branch);
        if let Some(tip) = self.resolve_ref(&b)? {
            return Ok(DataBranch {
                tip,
                source: BranchSource::Existing,
            });
        }
        if let Some(r) = remote {
            check_remote(r)?;
            if let Some(id) = self.resolve_ref(&tracking_ref(r, branch))? {
                return match self.update_ref(&b, &id, None, "matyan: init from remote")? {
                    RefUpdate::Updated => Ok(DataBranch {
                        tip: id,
                        source: BranchSource::FromRemote,
                    }),
                    RefUpdate::Moved { current } => self.existing(&b, current),
                };
            }
        }
        match self.create_root_commit(branch, root_message)? {
            CommitOutcome::Committed { commit } => Ok(DataBranch {
                tip: commit,
                source: BranchSource::Created,
            }),
            CommitOutcome::RefMoved { current } => self.existing(&b, current),
        }
    }

    fn existing(&self, b: &str, current: Option<ObjectId>) -> Result<DataBranch, GitError> {
        let tip = match current {
            Some(t) => t,
            None => self
                .resolve_ref(b)?
                .ok_or_else(|| GitError::parse("update-ref", format!("{b} vanished")))?,
        };
        Ok(DataBranch {
            tip,
            source: BranchSource::Existing,
        })
    }

    /// The root commit of a new data branch (runtime.md section 12, step 3.1–3.4): a blob
    /// `* -text\n` from `hash-object -w --no-filters --stdin`, a tree with `.gitattributes`
    /// from `mktree`, `commit-tree` with no parent, and a create-only `update-ref -m
    /// "matyan: init" B <c> ""`. Returns [`CommitOutcome::RefMoved`] if the branch already
    /// existed. The caller holds `write.lock`.
    pub fn create_root_commit(
        &self,
        branch: &str,
        message: &str,
    ) -> Result<CommitOutcome, GitError> {
        check_branch(branch)?;
        let blob = self.hash_bytes(ATTRIBUTES_CONTENT, true)?;
        let listing = format!("100644 blob {blob}\t{ATTRIBUTES_FILE}\n");
        let out = self.command(["mktree"]).stdin(listing).run()?;
        let tree = oid::parse_single("mktree", &out.stdout)?;
        let commit = self.commit_tree(&tree, &[], message)?;
        match self.update_ref(&branch_ref(branch), &commit, None, "matyan: init")? {
            RefUpdate::Updated => Ok(CommitOutcome::Committed { commit }),
            RefUpdate::Moved { current } => Ok(CommitOutcome::RefMoved { current }),
        }
    }

    /// Sync step S0 (runtime.md section 10): the worktrees that have `refs/heads/<b>`
    /// checked out, from `git worktree list --porcelain`. Sync must refuse if this is not
    /// empty (`the data branch <b> is checked out at <path>; switch that worktree to another
    /// branch`).
    pub fn worktrees_on_branch(&self, branch: &str) -> Result<Vec<PathBuf>, GitError> {
        check_branch(branch)?;
        let want = format!("branch {}", branch_ref(branch));
        let out = self
            .command(["worktree", "list", "--porcelain"])
            .read_only()
            .run()?;
        let text = out.stdout_text();
        let mut found = Vec::new();
        let mut current: Option<&str> = None;
        for line in text.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                current = Some(p);
            } else if line == want
                && let Some(p) = current
            {
                found.push(PathBuf::from(p));
            } else if line.is_empty() {
                current = None;
            }
        }
        Ok(found)
    }
}
