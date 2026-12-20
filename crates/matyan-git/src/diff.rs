//! Tree diffs (`diff-tree -r -z --raw --no-renames --no-abbrev`) and their structural
//! classification for P-reconcile and the P-gate (runtime.md section 9.4).

use std::collections::BTreeMap;
use std::fmt;

use crate::error::GitError;
use crate::oid::ObjectId;
use crate::paths::is_op_path;
use crate::repo::{Repo, failed};

/// The status letter of one raw diff entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffStatus {
    /// `A`: added.
    Added,
    /// `D`: deleted.
    Deleted,
    /// `M`: contents or mode changed.
    Modified,
    /// `T`: type changed (file, symlink, submodule).
    TypeChanged,
    /// `U`: unmerged (never in a tree-to-tree diff).
    Unmerged,
    /// Anything else (`C`, `R`, `X`, ...); `--no-renames` means it should not happen.
    Other(char),
}

impl DiffStatus {
    fn from_letter(c: char) -> DiffStatus {
        match c {
            'A' => DiffStatus::Added,
            'D' => DiffStatus::Deleted,
            'M' => DiffStatus::Modified,
            'T' => DiffStatus::TypeChanged,
            'U' => DiffStatus::Unmerged,
            other => DiffStatus::Other(other),
        }
    }
}

/// Git file modes as they appear in trees.
pub mod mode {
    /// A regular file.
    pub const REGULAR: u32 = 0o100644;
    /// An executable regular file.
    pub const EXECUTABLE: u32 = 0o100755;
    /// A symbolic link.
    pub const SYMLINK: u32 = 0o120000;
    /// A submodule (gitlink).
    pub const GITLINK: u32 = 0o160000;
    /// A tree (only in `ls-tree` without `-r`).
    pub const TREE: u32 = 0o040000;
    /// "No file" (the old side of an addition, the new side of a deletion).
    pub const NONE: u32 = 0;

    /// Whether `m` is a regular file mode that the gate accepts (100644 or 100755).
    pub fn is_regular(m: u32) -> bool {
        m == REGULAR || m == EXECUTABLE
    }
}

/// One entry of `git diff-tree -r -z --raw --no-renames --no-abbrev <from> <to>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawEntry {
    /// The mode on the `from` side (0 for an addition).
    pub old_mode: u32,
    /// The mode on the `to` side (0 for a deletion).
    pub new_mode: u32,
    /// The object on the `from` side (the null ID for an addition).
    pub old_id: ObjectId,
    /// The object on the `to` side (the null ID for a deletion).
    pub new_id: ObjectId,
    /// What happened.
    pub status: DiffStatus,
    /// The path, `/`-separated, relative to the tree root.
    pub path: String,
}

/// Parses `-z` raw diff output: `:<old mode> <new mode> <old id> <new id> <status> NUL
/// <path> NUL`, repeated.
pub fn parse_raw_diff(bytes: &[u8]) -> Result<Vec<RawEntry>, GitError> {
    let bad = |d: String| GitError::parse("diff-tree", d);
    let mut entries = Vec::new();
    let mut fields = bytes.split(|b| *b == 0);
    while let Some(meta) = fields.next() {
        if meta.is_empty() {
            continue;
        }
        let meta = std::str::from_utf8(meta).map_err(|_| bad("non-UTF-8 header".into()))?;
        let meta = meta
            .strip_prefix(':')
            .ok_or_else(|| bad(format!("bad header {meta:?}")))?;
        let parts: Vec<&str> = meta.split(' ').collect();
        if parts.len() != 5 {
            return Err(bad(format!("bad header {meta:?}")));
        }
        let parse_mode =
            |s: &str| u32::from_str_radix(s, 8).map_err(|_| bad(format!("bad mode {s:?}")));
        let status_letter = parts[4]
            .chars()
            .next()
            .ok_or_else(|| bad("empty status".into()))?;
        let path = fields.next().ok_or_else(|| bad("missing path".into()))?;
        let path = String::from_utf8(path.to_vec())
            .map_err(|_| bad(format!("non-UTF-8 path {}", String::from_utf8_lossy(path))))?;
        entries.push(RawEntry {
            old_mode: parse_mode(parts[0])?,
            new_mode: parse_mode(parts[1])?,
            old_id: ObjectId::parse(parts[2])?,
            new_id: ObjectId::parse(parts[3])?,
            status: DiffStatus::from_letter(status_letter),
            path,
        });
    }
    Ok(entries)
}

/// An accepted addition at an op path: the caller still has to validate the blob's bytes
/// with its path (format.md section 4.3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Addition {
    /// The path in the tree, for example `ops/2026-12/<name>.json` or, in repo mode,
    /// `<project dir>/ops/2026-12/<name>.json`.
    pub path: String,
    /// 100644 or 100755.
    pub mode: u32,
    /// The blob.
    pub blob: ObjectId,
}

/// Why an entry at an op path was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RejectReason {
    /// The file exists on both sides with different content or mode.
    Modified,
    /// The file was removed.
    Deleted,
    /// The entry changed type (file, symlink, submodule).
    TypeChanged,
    /// A symlink (mode 120000) was added.
    Symlink,
    /// A submodule (mode 160000) was added.
    Submodule,
    /// Any other mode or status, or an op path that could leave the data dir (a `..`, `.`
    /// or empty segment, a `\`, a drive prefix).
    Unsupported,
}

impl RejectReason {
    /// The word used in reports: `modified`, `deleted`, `type changed`, `symlink`,
    /// `submodule`, `unsupported`.
    pub fn as_str(self) -> &'static str {
        match self {
            RejectReason::Modified => "modified",
            RejectReason::Deleted => "deleted",
            RejectReason::TypeChanged => "type changed",
            RejectReason::Symlink => "symlink",
            RejectReason::Submodule => "submodule",
            RejectReason::Unsupported => "unsupported",
        }
    }
}

impl fmt::Display for RejectReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A refused entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rejection {
    /// The path.
    pub path: String,
    /// Why.
    pub reason: RejectReason,
}

/// A diff split the way runtime.md section 9.4 judges it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Additions at op paths with a regular mode, sorted by path. The caller validates
    /// their bytes.
    pub additions: Vec<Addition>,
    /// Entries at op paths that are not plain additions. Any one of them makes the diff
    /// unacceptable (P-reconcile: "data branch changed outside Matyan"; P-gate: the merge
    /// is refused).
    pub rejected: Vec<Rejection>,
    /// Entries at non-op paths, in diff order. runtime.md lets them change freely (the
    /// report lists them as ignored; a union merge applies them, theirs winning);
    /// format.md section 10 refuses all but the root `.gitattributes`. The engine chooses.
    pub non_op: Vec<RawEntry>,
}

impl Changes {
    /// No rejections.
    pub fn is_clean(&self) -> bool {
        self.rejected.is_empty()
    }

    /// Splits raw entries into additions, rejections and non-op entries.
    pub fn classify(entries: Vec<RawEntry>) -> Changes {
        let mut out = Changes::default();
        for e in entries {
            if !is_op_path(&e.path) {
                out.non_op.push(e);
                continue;
            }
            // A tree from a remote can hold any entry name (fetch does not fsck), so an op
            // path such as `../../x/ops/2026-12/<name>.json` would make the caller write
            // outside the data dir. No project dir has such a segment (format.md section 2).
            // A `.git` segment is refused too: a fast-forward would take it, while the
            // union merge cannot (`update-index` skips it), so replicas would disagree.
            if !is_safe_tree_path(&e.path) {
                out.rejected.push(Rejection {
                    path: e.path,
                    reason: RejectReason::Unsupported,
                });
                continue;
            }
            match e.status {
                DiffStatus::Added if mode::is_regular(e.new_mode) => out.additions.push(Addition {
                    path: e.path,
                    mode: e.new_mode,
                    blob: e.new_id,
                }),
                DiffStatus::Added => out.rejected.push(Rejection {
                    path: e.path,
                    reason: match e.new_mode {
                        mode::SYMLINK => RejectReason::Symlink,
                        mode::GITLINK => RejectReason::Submodule,
                        _ => RejectReason::Unsupported,
                    },
                }),
                DiffStatus::Modified => out.rejected.push(Rejection {
                    path: e.path,
                    reason: RejectReason::Modified,
                }),
                DiffStatus::Deleted => out.rejected.push(Rejection {
                    path: e.path,
                    reason: RejectReason::Deleted,
                }),
                DiffStatus::TypeChanged => out.rejected.push(Rejection {
                    path: e.path,
                    reason: RejectReason::TypeChanged,
                }),
                DiffStatus::Unmerged | DiffStatus::Other(_) => out.rejected.push(Rejection {
                    path: e.path,
                    reason: RejectReason::Unsupported,
                }),
            }
        }
        out.additions.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    /// Merges the classification of another base into this one: additions and rejections
    /// are united (deduplicated by path); non-op entries are kept from the first base only.
    fn absorb(&mut self, other: Changes) {
        let mut adds: BTreeMap<String, Addition> = self
            .additions
            .drain(..)
            .map(|a| (a.path.clone(), a))
            .collect();
        for a in other.additions {
            adds.entry(a.path.clone()).or_insert(a);
        }
        self.additions = adds.into_values().collect();
        for r in other.rejected {
            if !self.rejected.contains(&r) {
                self.rejected.push(r);
            }
        }
    }
}

/// Whether every `/`-separated segment of a tree path can be joined to a directory without
/// leaving it, on every platform, and git would put it in an index: no empty, `.` or `..`
/// segment, no `\` (a separator on Windows), no Windows drive prefix (`C:`) and no `.git`.
pub(crate) fn is_safe_tree_path(path: &str) -> bool {
    path.split('/').all(|seg| {
        let b = seg.as_bytes();
        !seg.is_empty()
            && seg != "."
            && seg != ".."
            && !seg.contains('\\')
            && !(b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
            && !is_dotgit_segment(seg)
    })
}

/// Whether a segment names `.git` the way git's `verify_path` sees it, so that `update-index`
/// skips the path: in any case, with NTFS's trailing dots, spaces and `:<stream>`, as the
/// NTFS short name `git~1`, or with code points that HFS+ ignores.
fn is_dotgit_segment(seg: &str) -> bool {
    let visible: String = seg
        .chars()
        .filter(|c| {
            !matches!(
                c,
                '\u{200c}'..='\u{200f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{206a}'..='\u{206f}'
                    | '\u{feff}'
            )
        })
        .collect();
    let name = visible.split(':').next().unwrap_or("");
    let name = name.trim_end_matches(['.', ' ']);
    name.eq_ignore_ascii_case(".git") || name.eq_ignore_ascii_case("git~1")
}

/// How the incoming commit `R` relates to ours, `H`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    /// `R = H`, or `R` is an ancestor of `H`: nothing is incoming (P-merge step 1).
    UpToDate,
    /// `H` is an ancestor of `R`: the merge is a fast-forward.
    FastForward,
    /// Neither contains the other (including unrelated histories): a union merge.
    Diverged,
}

/// The P-gate's view of an incoming commit (runtime.md section 9.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Incoming {
    /// Our tip, `H`.
    pub ours: ObjectId,
    /// The incoming commit, `R`.
    pub theirs: ObjectId,
    /// How they relate. For [`Relation::UpToDate`] the other fields are empty.
    pub relation: Relation,
    /// Every merge base (`git merge-base --all`). Empty for unrelated histories, in which
    /// case the diff was taken from the empty tree.
    pub bases: Vec<ObjectId>,
    /// The union of the diffs from every base to `R`. Non-op entries come from the first
    /// base (or the empty tree).
    pub changes: Changes,
}

impl Incoming {
    /// Whether anything is incoming at all.
    pub fn has_news(&self) -> bool {
        self.relation != Relation::UpToDate
    }

    /// Whether the structural gate passed (no rejections). The caller must still validate
    /// every addition's bytes before merging.
    pub fn is_clean(&self) -> bool {
        self.changes.is_clean()
    }
}

impl Repo {
    /// `git diff-tree -r -z --raw --no-renames --no-abbrev <from> <to>`, where `from = None`
    /// means the empty tree. Both sides may be commits or trees. The plumbing `diff-tree` is
    /// used instead of runtime.md's `git diff --raw`: the output is the same, and it does
    /// not read the user's `diff.*` settings.
    pub fn diff_trees(
        &self,
        from: Option<&ObjectId>,
        to: &ObjectId,
    ) -> Result<Vec<RawEntry>, GitError> {
        let from = match from {
            Some(f) => f.clone(),
            None => self.empty_tree()?,
        };
        let out = self
            .command([
                "diff-tree",
                "-r",
                "-z",
                "--raw",
                "--no-renames",
                "--no-abbrev",
                from.as_str(),
                to.as_str(),
            ])
            .run()?;
        parse_raw_diff(&out.stdout)
    }

    /// The classified diff from `from` (`None`: the empty tree) to `to`. This is
    /// P-reconcile's steps 2–3 with `from = materialized` and `to = tip`.
    pub fn changes(&self, from: Option<&ObjectId>, to: &ObjectId) -> Result<Changes, GitError> {
        Ok(Changes::classify(self.diff_trees(from, to)?))
    }

    /// How `theirs` relates to `ours` (P-merge steps 1 and 3).
    pub fn relation(&self, ours: &ObjectId, theirs: &ObjectId) -> Result<Relation, GitError> {
        if ours == theirs || self.is_ancestor(theirs, ours)? {
            Ok(Relation::UpToDate)
        } else if self.is_ancestor(ours, theirs)? {
            Ok(Relation::FastForward)
        } else {
            Ok(Relation::Diverged)
        }
    }

    /// The P-gate's steps 1–3 and 5 (runtime.md section 9.4): the relation, every merge
    /// base, and the classified diff from each base to `theirs`. Step 4, validating every
    /// added blob with its path, is the caller's (read them with [`Repo::blobs`]).
    pub fn inspect_incoming(
        &self,
        ours: &ObjectId,
        theirs: &ObjectId,
    ) -> Result<Incoming, GitError> {
        let relation = self.relation(ours, theirs)?;
        if relation == Relation::UpToDate {
            return Ok(Incoming {
                ours: ours.clone(),
                theirs: theirs.clone(),
                relation,
                bases: Vec::new(),
                changes: Changes::default(),
            });
        }
        let bases = self.merge_bases(ours, theirs)?;
        let mut changes: Option<Changes> = None;
        if bases.is_empty() {
            changes = Some(self.changes(None, theirs)?);
        }
        for base in &bases {
            let c = self.changes(Some(base), theirs)?;
            match changes.as_mut() {
                None => changes = Some(c),
                Some(acc) => acc.absorb(c),
            }
        }
        Ok(Incoming {
            ours: ours.clone(),
            theirs: theirs.clone(),
            relation,
            bases,
            changes: changes.unwrap_or_default(),
        })
    }

    /// The paths of op-path additions in `git diff-tree -r -z --no-renames
    /// --diff-filter=A <from> <to>` (`from = None`: the empty tree), run with
    /// `--no-optional-locks`. This counts `unpushed` and `incoming` (runtime.md section 11)
    /// and the sync report's `pushed`.
    pub fn op_additions(
        &self,
        from: Option<&ObjectId>,
        to: &ObjectId,
    ) -> Result<Vec<String>, GitError> {
        let from = match from {
            Some(f) => f.clone(),
            None => self.empty_tree()?,
        };
        let out = self
            .command([
                "diff-tree",
                "-r",
                "-z",
                "--no-renames",
                "--no-abbrev",
                "--diff-filter=A",
                from.as_str(),
                to.as_str(),
            ])
            .read_only()
            .output()?;
        if !out.success() {
            return Err(failed("diff-tree", &out));
        }
        Ok(parse_raw_diff(&out.stdout)?
            .into_iter()
            .filter(|e| is_op_path(&e.path))
            .map(|e| e.path)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const Z: &str = "0000000000000000000000000000000000000000";
    const A: &str = "1111111111111111111111111111111111111111";
    const B: &str = "2222222222222222222222222222222222222222";

    fn raw(old: &str, new: &str, oid_old: &str, oid_new: &str, st: &str, path: &str) -> Vec<u8> {
        format!(":{old} {new} {oid_old} {oid_new} {st}\0{path}\0").into_bytes()
    }

    #[test]
    fn parses_and_classifies() {
        let mut bytes = Vec::new();
        bytes.extend(raw("000000", "100644", Z, A, "A", "ops/2026-12/a.json"));
        bytes.extend(raw("000000", "100755", Z, A, "A", "p/ops/2026-12/b.json"));
        bytes.extend(raw("100644", "100644", A, B, "M", "ops/2026-12/c.json"));
        bytes.extend(raw("100644", "000000", A, Z, "D", "ops/2026-12/d.json"));
        bytes.extend(raw("000000", "120000", Z, A, "A", "ops/2026-12/e.json"));
        bytes.extend(raw("000000", "160000", Z, A, "A", "ops/sub"));
        bytes.extend(raw("100644", "120000", A, B, "T", "ops/2026-12/f.json"));
        bytes.extend(raw("000000", "100644", Z, A, "A", "README.md"));
        bytes.extend(raw("000000", "100644", Z, A, "A", "notops/x"));
        let entries = parse_raw_diff(&bytes).unwrap();
        assert_eq!(entries.len(), 9);
        assert_eq!(entries[2].status, DiffStatus::Modified);
        let c = Changes::classify(entries);
        let adds: Vec<&str> = c.additions.iter().map(|a| a.path.as_str()).collect();
        assert_eq!(adds, ["ops/2026-12/a.json", "p/ops/2026-12/b.json"]);
        let rej: Vec<(&str, RejectReason)> = c
            .rejected
            .iter()
            .map(|r| (r.path.as_str(), r.reason))
            .collect();
        assert_eq!(
            rej,
            [
                ("ops/2026-12/c.json", RejectReason::Modified),
                ("ops/2026-12/d.json", RejectReason::Deleted),
                ("ops/2026-12/e.json", RejectReason::Symlink),
                ("ops/sub", RejectReason::Submodule),
                ("ops/2026-12/f.json", RejectReason::TypeChanged),
            ]
        );
        let non_op: Vec<&str> = c.non_op.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(non_op, ["README.md", "notops/x"]);
        assert!(!c.is_clean());
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_raw_diff(b"100644 x\0p\0").is_err());
        assert!(parse_raw_diff(b":000000 100644 abc def A\0p\0").is_err());
        assert!(parse_raw_diff(&raw("000000", "100644", Z, A, "A", "p")[..60]).is_err());
        assert!(parse_raw_diff(b"").unwrap().is_empty());
    }
}
