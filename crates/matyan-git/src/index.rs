//! The scratch index `X` (`<lock dir>/data.index`, used only through `GIT_INDEX_FILE`), and
//! the two procedures built on it: P-commit and the union merge of P-merge (runtime.md
//! section 9.4). All of it runs under `write.lock`.

use std::path::{Path, PathBuf};

use crate::diff::{DiffStatus, Incoming, RawEntry, Relation, mode};
use crate::error::GitError;
use crate::oid::{self, ObjectId};
use crate::repo::{RefUpdate, Repo, branch_ref, check_branch};

/// One record for `git update-index -z --add --index-info`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IndexRecord {
    /// Add or replace a path: `<mode> SP <id> TAB <path> NUL`.
    Add {
        /// The mode, normally [`mode::REGULAR`].
        mode: u32,
        /// The blob (or, for mode 160000, the commit).
        id: ObjectId,
        /// The `/`-separated path.
        path: String,
    },
    /// Remove a path: `0 SP <null id> TAB <path> NUL`.
    Remove {
        /// The `/`-separated path.
        path: String,
    },
}

impl IndexRecord {
    /// A regular file (mode 100644).
    pub fn file(path: impl Into<String>, blob: ObjectId) -> IndexRecord {
        IndexRecord::Add {
            mode: mode::REGULAR,
            id: blob,
            path: path.into(),
        }
    }

    fn path(&self) -> &str {
        match self {
            IndexRecord::Add { path, .. } | IndexRecord::Remove { path } => path,
        }
    }

    /// The record that makes the index side of a union merge take `theirs` for a non-op
    /// entry: the new entry, or a removal for a deletion.
    pub fn theirs(entry: &RawEntry) -> IndexRecord {
        if entry.status == DiffStatus::Deleted || entry.new_mode == mode::NONE {
            IndexRecord::Remove {
                path: entry.path.clone(),
            }
        } else {
            IndexRecord::Add {
                mode: entry.new_mode,
                id: entry.new_id.clone(),
                path: entry.path.clone(),
            }
        }
    }
}

/// The scratch index file. Never the user's index: it is always passed as
/// `GIT_INDEX_FILE`, so `<G>/index` is never read, written or locked.
#[derive(Debug)]
pub struct ScratchIndex<'r> {
    repo: &'r Repo,
    path: PathBuf,
}

impl Repo {
    /// The scratch index at `path` (`<lock dir>/data.index`).
    pub fn scratch_index(&self, path: impl Into<PathBuf>) -> ScratchIndex<'_> {
        ScratchIndex {
            repo: self,
            path: path.into(),
        }
    }
}

impl ScratchIndex<'_> {
    /// The index file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// `GIT_INDEX_FILE=X git read-tree <tree-ish>`, or `read-tree --empty` for `None`
    /// (P-commit step 3). First deletes a `X.lock` that a killed git left behind: only
    /// Matyan uses `X`, and the caller holds `write.lock` (runtime.md section 16).
    pub fn reset(&self, treeish: Option<&ObjectId>) -> Result<(), GitError> {
        let mut lock = self.path.clone().into_os_string();
        lock.push(".lock");
        let lock = PathBuf::from(lock);
        match std::fs::remove_file(&lock) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(GitError::io(format!("removing {}", lock.display()), e)),
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| GitError::io(format!("creating {}", parent.display()), e))?;
        }
        let args: Vec<&str> = match treeish {
            Some(t) => vec!["read-tree", t.as_str()],
            None => vec!["read-tree", "--empty"],
        };
        self.repo.command(&args).index_file(&self.path).run()?;
        Ok(())
    }

    /// `GIT_INDEX_FILE=X git ls-files -z`: the tracked paths (P-commit step 4).
    pub fn paths(&self) -> Result<Vec<String>, GitError> {
        let out = self
            .repo
            .command(["ls-files", "-z"])
            .index_file(&self.path)
            .run()?;
        out.stdout
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| {
                String::from_utf8(p.to_vec())
                    .map_err(|_| GitError::parse("ls-files", "non-UTF-8 path"))
            })
            .collect()
    }

    /// `GIT_INDEX_FILE=X git update-index -z --add --index-info` with these records
    /// (P-commit step 7, P-merge steps 3.2–3.3).
    pub fn apply(&self, records: &[IndexRecord]) -> Result<(), GitError> {
        if records.is_empty() {
            return Ok(());
        }
        let null = self.repo.object_format().null_id();
        let mut input = Vec::new();
        for r in records {
            let p = r.path();
            if p.is_empty() || p.contains('\0') || p.starts_with('/') || p.ends_with('/') {
                return Err(GitError::InvalidInput(format!("bad index path {p:?}")));
            }
            match r {
                IndexRecord::Add { mode, id, path } => {
                    input.extend(format!("{mode:o} {id}\t{path}").bytes());
                }
                IndexRecord::Remove { path } => {
                    input.extend(format!("0 {null}\t{path}").bytes());
                }
            }
            input.push(0);
        }
        self.repo
            .command(["update-index", "-z", "--add", "--index-info"])
            .index_file(&self.path)
            .stdin(input)
            .run()?;
        Ok(())
    }

    /// `GIT_INDEX_FILE=X git write-tree` (P-commit step 8).
    pub fn write_tree(&self) -> Result<ObjectId, GitError> {
        let out = self
            .repo
            .command(["write-tree"])
            .index_file(&self.path)
            .run()?;
        oid::parse_single("write-tree", &out.stdout)
    }
}

/// Inputs of [`Repo::commit_records`].
#[derive(Clone, Debug)]
pub struct CommitRequest<'a> {
    /// The data branch name `<b>`; the ref is `refs/heads/<b>`.
    pub branch: &'a str,
    /// The scratch index `X`.
    pub index_file: &'a Path,
    /// `old`, the branch tip the commit builds on; `None` for the first commit, which then
    /// has no parent and requires that the branch does not exist yet.
    pub parent: Option<&'a ObjectId>,
    /// What to add (usually one [`IndexRecord::file`] per pending file).
    pub records: &'a [IndexRecord],
    /// The commit message, for example `matyan: 3 changes from laptop`.
    pub message: &'a str,
}

/// The result of [`Repo::commit_records`] and [`Repo::create_root_commit`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommitOutcome {
    /// The branch now points at `commit`.
    Committed {
        /// The new tip.
        commit: ObjectId,
    },
    /// The branch was not at the expected value, so nothing changed: another process moved
    /// it. Start over from reading the tip (P-commit: at most 3 times).
    RefMoved {
        /// Where the branch is now.
        current: Option<ObjectId>,
    },
}

/// The result of [`Repo::merge_incoming`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeOutcome {
    /// Nothing was incoming; the branch did not move.
    UpToDate,
    /// The branch moved forward to `theirs`.
    FastForward {
        /// The new tip (= `theirs`).
        commit: ObjectId,
    },
    /// A union merge commit with parents `ours` and `theirs`.
    Merged {
        /// The new tip.
        commit: ObjectId,
    },
    /// The branch was no longer at `ours`; nothing changed.
    RefMoved {
        /// Where the branch is now.
        current: Option<ObjectId>,
    },
}

impl MergeOutcome {
    /// The new tip, if the branch moved.
    pub fn commit(&self) -> Option<&ObjectId> {
        match self {
            MergeOutcome::FastForward { commit } | MergeOutcome::Merged { commit } => Some(commit),
            _ => None,
        }
    }
}

/// Inputs of [`Repo::merge_incoming`].
#[derive(Clone, Debug)]
pub struct MergeRequest<'a> {
    /// The data branch name `<b>`.
    pub branch: &'a str,
    /// The scratch index `X`.
    pub index_file: &'a Path,
    /// The inspected incoming commit, whose additions the caller has validated.
    pub incoming: &'a Incoming,
    /// Whether a union merge applies the non-op entries of `incoming.changes.non_op`,
    /// theirs winning (runtime.md P-merge step 3.3); `false` keeps our non-op paths as they
    /// are. A fast-forward always takes `theirs` as it is, non-op paths included, so an
    /// engine that refuses non-op changes (format.md section 10) must check
    /// `incoming.changes.non_op` before merging.
    pub apply_non_op: bool,
    /// The merge commit's message, for example `matyan: merge origin/matyan-data`.
    pub message: &'a str,
}

impl Repo {
    /// P-commit steps 3 and 7–10 (runtime.md section 9.4): read `parent` (or nothing) into
    /// the scratch index, add the records, write the tree, create the commit and move
    /// `refs/heads/<b>` with a compare-and-set from `parent`.
    ///
    /// The caller does steps 1–2 (reading `old`, P-reconcile), 4–6 (finding and validating
    /// the pending files, [`Repo::hash_files`] with `write = true`) and 11 (`materialized`,
    /// the index flags), and starts over on [`CommitOutcome::RefMoved`]. Holds no lock
    /// itself: the caller holds `write.lock`.
    pub fn commit_records(&self, req: &CommitRequest<'_>) -> Result<CommitOutcome, GitError> {
        check_branch(req.branch)?;
        if req.records.is_empty() {
            return Err(GitError::InvalidInput("nothing to commit".into()));
        }
        let index = self.scratch_index(req.index_file);
        index.reset(req.parent)?;
        index.apply(req.records)?;
        let tree = index.write_tree()?;
        let parents: Vec<&ObjectId> = req.parent.into_iter().collect();
        let commit = self.commit_tree(&tree, &parents, req.message)?;
        match self.update_ref(
            &branch_ref(req.branch),
            &commit,
            req.parent,
            "matyan: commit",
        )? {
            RefUpdate::Updated => Ok(CommitOutcome::Committed { commit }),
            RefUpdate::Moved { current } => Ok(CommitOutcome::RefMoved { current }),
        }
    }

    /// P-merge steps 3–4 (runtime.md section 9.4), after the caller ran the gate
    /// ([`Repo::inspect_incoming`] and validation of every addition): a fast-forward when
    /// `ours` is an ancestor of `theirs`, else the union of `ours` and every addition (and,
    /// if asked, the non-op entries) committed with parents `ours` and `theirs`; then a
    /// compare-and-set of `refs/heads/<b>` from `ours`. Refuses an `incoming` with
    /// rejections. The caller then runs P-reconcile and ingests (step 5).
    pub fn merge_incoming(&self, req: &MergeRequest<'_>) -> Result<MergeOutcome, GitError> {
        check_branch(req.branch)?;
        let inc = req.incoming;
        if !inc.is_clean() {
            return Err(GitError::InvalidInput(format!(
                "incoming commit {} failed the gate ({} rejected paths); refusing to merge",
                inc.theirs,
                inc.changes.rejected.len()
            )));
        }
        let (new, fast_forward) = match inc.relation {
            Relation::UpToDate => return Ok(MergeOutcome::UpToDate),
            Relation::FastForward => (inc.theirs.clone(), true),
            Relation::Diverged => {
                let index = self.scratch_index(req.index_file);
                index.reset(Some(&inc.ours))?;
                let mut records: Vec<IndexRecord> = inc
                    .changes
                    .additions
                    .iter()
                    .map(|a| IndexRecord::Add {
                        mode: a.mode,
                        id: a.blob.clone(),
                        path: a.path.clone(),
                    })
                    .collect();
                if req.apply_non_op {
                    records.extend(inc.changes.non_op.iter().map(IndexRecord::theirs));
                }
                index.apply(&records)?;
                let tree = index.write_tree()?;
                // `--index-info` silently replaces a directory with a file of the same name
                // (and the other way round), so an incoming non-op entry such as a file
                // `ops` over our `ops/` directory would drop our op files, which the gate
                // cannot see because it judges `base..R` only. It also skips, with exit 0,
                // a path that git refuses (a `.git` segment in any case, `git~1`, ...), so
                // a gated addition can go missing, and every replica that has `R` would
                // then see our merge delete it. The union must hold every op file of both
                // sides, unchanged.
                for (side, label) in [(&inc.ours, "our"), (&inc.theirs, "their")] {
                    let lost = self.changes(Some(side), &tree)?;
                    if lost.is_clean() {
                        continue;
                    }
                    let paths: Vec<String> = lost
                        .rejected
                        .iter()
                        .take(5)
                        .map(|r| format!("{} ({})", r.path, r.reason))
                        .collect();
                    return Err(GitError::InvalidInput(format!(
                        "the union of {} and {} would change or remove {} of {label} op \
                         files ({}); refusing to merge",
                        inc.ours,
                        inc.theirs,
                        lost.rejected.len(),
                        paths.join(", ")
                    )));
                }
                let commit = self.commit_tree(&tree, &[&inc.ours, &inc.theirs], req.message)?;
                (commit, false)
            }
        };
        match self.update_ref(
            &branch_ref(req.branch),
            &new,
            Some(&inc.ours),
            "matyan: merge",
        )? {
            RefUpdate::Updated if fast_forward => Ok(MergeOutcome::FastForward { commit: new }),
            RefUpdate::Updated => Ok(MergeOutcome::Merged { commit: new }),
            RefUpdate::Moved { current } => Ok(MergeOutcome::RefMoved { current }),
        }
    }
}
