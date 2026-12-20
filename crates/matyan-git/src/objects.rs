//! Objects: hashing files and bytes, reading blobs with `cat-file --batch`, listing trees,
//! creating commits.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use crate::diff::is_safe_tree_path;
use crate::diff::mode;
use crate::error::GitError;
use crate::oid::{self, ObjectId};
use crate::paths::is_op_path;
use crate::repo::Repo;

/// How many objects one `cat-file --batch` process reads before the next one starts, so
/// that memory stays bounded when a fresh clone materializes 100k files.
const BLOB_CHUNK: usize = 1000;

/// How many files one `hash-object --stdin-paths` process hashes. Every git command has
/// the local timeout (60 s), and hashing reads (and with `-w` writes) one file per path:
/// a big P-commit (an import of thousands of tickets) on a slow disk, or on Windows with a
/// virus scanner, must not need more than that from a single process.
const HASH_CHUNK: usize = 500;

/// One blob read by [`Repo::blobs`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blob {
    /// Its ID.
    pub id: ObjectId,
    /// Its bytes.
    pub data: Vec<u8>,
}

/// The kind of a tree entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObjectKind {
    /// A file or symlink.
    Blob,
    /// A directory.
    Tree,
    /// A submodule.
    Commit,
}

/// One entry of `git ls-tree -r -z --full-tree <tree-ish>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeEntry {
    /// The mode (100644, 100755, 120000, 160000).
    pub mode: u32,
    /// The kind.
    pub kind: ObjectKind,
    /// The object.
    pub id: ObjectId,
    /// The `/`-separated path from the tree root.
    pub path: String,
}

/// How a committed file differs from the data dir ([`Repo::compare_with_dir`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirMismatch {
    /// The file is missing from the data dir.
    Missing,
    /// Something other than a regular file is at the path.
    NotAFile,
    /// The file's bytes hash to another blob.
    Differs {
        /// The blob ID of the file in the data dir.
        actual: ObjectId,
    },
}

impl Repo {
    /// `git hash-object [-w] --no-filters --stdin-paths`: the blob IDs of files, in order.
    /// The paths must be absolute and must not contain line breaks. `--no-filters` means
    /// the bytes are taken as they are: no line-ending conversion, whatever the config.
    /// With `write`, the blobs are stored (P-commit step 6). One process hashes at most 500
    /// files, so each stays well inside the local timeout however many files there are.
    pub fn hash_files(&self, paths: &[PathBuf], write: bool) -> Result<Vec<ObjectId>, GitError> {
        let mut lines = Vec::with_capacity(paths.len());
        for p in paths {
            let s = p.to_str().ok_or_else(|| {
                GitError::InvalidInput(format!("path is not UTF-8: {}", p.display()))
            })?;
            if !p.is_absolute() || s.contains(['\n', '\r']) || s.starts_with('"') {
                return Err(GitError::InvalidInput(format!(
                    "hash_files needs absolute paths without line breaks: {s:?}"
                )));
            }
            lines.push(s);
        }
        let mut args = vec!["hash-object"];
        if write {
            args.push("-w");
        }
        args.extend(["--no-filters", "--stdin-paths"]);
        let mut ids = Vec::with_capacity(paths.len());
        for chunk in lines.chunks(HASH_CHUNK) {
            let mut input = String::new();
            for s in chunk {
                input.push_str(s);
                input.push('\n');
            }
            let out = self.command(&args).stdin(input).run()?;
            let got: Vec<ObjectId> = out
                .stdout_text()
                .lines()
                .map(|l| ObjectId::parse(l.trim()))
                .collect::<Result<_, _>>()?;
            if got.len() != chunk.len() {
                return Err(GitError::parse(
                    "hash-object",
                    format!("{} ids for {} paths", got.len(), chunk.len()),
                ));
            }
            ids.extend(got);
        }
        Ok(ids)
    }

    /// `git hash-object [-w] --no-filters --stdin`: the blob ID of `data`.
    pub fn hash_bytes(&self, data: &[u8], write: bool) -> Result<ObjectId, GitError> {
        let mut args = vec!["hash-object"];
        if write {
            args.push("-w");
        }
        args.extend(["--no-filters", "--stdin"]);
        let out = self.command(&args).stdin(data.to_vec()).run()?;
        oid::parse_single("hash-object", &out.stdout)
    }

    /// Reads blobs with `git cat-file --batch` (one process per 1000 IDs), in the order
    /// given. Each item is a [`Blob`], [`GitError::MissingObject`] for an ID the repository
    /// lacks, or a parse error if the object is not a blob.
    pub fn blobs<'a>(&'a self, ids: &'a [ObjectId]) -> Blobs<'a> {
        Blobs {
            repo: self,
            ids,
            next: 0,
            buf: VecDeque::new(),
            failed: false,
        }
    }

    /// Reads one blob.
    pub fn read_blob(&self, id: &ObjectId) -> Result<Vec<u8>, GitError> {
        let ids = [id.clone()];
        let mut it = self.blobs(&ids);
        match it.next() {
            Some(r) => r.map(|b| b.data),
            None => Err(GitError::MissingObject(id.clone())),
        }
    }

    /// `git ls-tree -r -z --full-tree <tree-ish>`: every blob and submodule entry of a
    /// commit or tree, for materialization and `doctor`.
    pub fn list_tree(&self, treeish: &ObjectId) -> Result<Vec<TreeEntry>, GitError> {
        let out = self
            .command(["ls-tree", "-r", "-z", "--full-tree", treeish.as_str()])
            .run()?;
        parse_ls_tree(&out.stdout)
    }

    /// `git commit-tree <tree> [-p <parent>]... -m <message>`, with the fallback identity
    /// when git has none.
    pub fn commit_tree(
        &self,
        tree: &ObjectId,
        parents: &[&ObjectId],
        message: &str,
    ) -> Result<ObjectId, GitError> {
        let mut args: Vec<&str> = vec!["commit-tree", tree.as_str()];
        for p in parents {
            args.push("-p");
            args.push(p.as_str());
        }
        args.push("-m");
        args.push(message);
        let out = self.command(&args).identity().run()?;
        oid::parse_single("commit-tree", &out.stdout)
    }

    /// Which committed op files of `treeish` differ from the files under `dir` (the data
    /// dir, whose root is the tree root): missing, not a regular file, or other bytes. Files
    /// in `dir` that the tree lacks (pending changes) are not reported. Hashes every
    /// committed file, so it is meant for `doctor` and repairs, not for every sync. An op
    /// path that would leave `dir` (a `..` segment, ...; see the gate) is skipped, never
    /// looked at: a branch changed outside Matyan may hold one, and P-reconcile refuses it.
    pub fn compare_with_dir(
        &self,
        treeish: &ObjectId,
        dir: &Path,
    ) -> Result<Vec<(String, DirMismatch)>, GitError> {
        let dir = crate::exec::absolute(dir)?;
        let entries: Vec<TreeEntry> = self
            .list_tree(treeish)?
            .into_iter()
            .filter(|e| is_op_path(&e.path) && is_safe_tree_path(&e.path))
            .collect();
        let mut mismatches = Vec::new();
        let mut to_hash: Vec<(usize, PathBuf)> = Vec::new();
        for (i, e) in entries.iter().enumerate() {
            let mut p = dir.clone();
            for seg in e.path.split('/') {
                p.push(seg);
            }
            match std::fs::symlink_metadata(&p) {
                // NotADirectory: a file stands where a parent directory should be.
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) =>
                {
                    mismatches.push((e.path.clone(), DirMismatch::Missing));
                }
                Err(err) => return Err(GitError::io(format!("reading {}", p.display()), err)),
                Ok(m) if !m.is_file() => {
                    mismatches.push((e.path.clone(), DirMismatch::NotAFile));
                }
                Ok(_) => to_hash.push((i, p)),
            }
        }
        let paths: Vec<PathBuf> = to_hash.iter().map(|(_, p)| p.clone()).collect();
        let ids = self.hash_files(&paths, false)?;
        for ((i, _), actual) in to_hash.iter().zip(ids) {
            if entries[*i].id != actual {
                mismatches.push((entries[*i].path.clone(), DirMismatch::Differs { actual }));
            }
        }
        mismatches.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(mismatches)
    }

    fn read_blob_chunk(&self, ids: &[ObjectId]) -> Result<Vec<Result<Blob, GitError>>, GitError> {
        let mut input = String::with_capacity(ids.len() * 65);
        for id in ids {
            input.push_str(id.as_str());
            input.push('\n');
        }
        let out = self.command(["cat-file", "--batch"]).stdin(input).run()?;
        parse_batch(ids, &out.stdout)
    }
}

/// The iterator returned by [`Repo::blobs`].
pub struct Blobs<'a> {
    repo: &'a Repo,
    ids: &'a [ObjectId],
    next: usize,
    buf: VecDeque<Result<Blob, GitError>>,
    failed: bool,
}

impl Iterator for Blobs<'_> {
    type Item = Result<Blob, GitError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        if self.buf.is_empty() && self.next < self.ids.len() {
            let end = (self.next + BLOB_CHUNK).min(self.ids.len());
            let chunk = &self.ids[self.next..end];
            self.next = end;
            match self.repo.read_blob_chunk(chunk) {
                Ok(items) => self.buf.extend(items),
                Err(e) => {
                    self.failed = true;
                    return Some(Err(e));
                }
            }
        }
        self.buf.pop_front()
    }
}

/// Parses `cat-file --batch` output: `<id> <type> <size> LF <bytes> LF` per object, or
/// `<input> missing LF`.
fn parse_batch(ids: &[ObjectId], out: &[u8]) -> Result<Vec<Result<Blob, GitError>>, GitError> {
    let bad = |d: String| GitError::parse("cat-file", d);
    let mut items = Vec::with_capacity(ids.len());
    let mut pos = 0;
    for id in ids {
        let rest = &out[pos..];
        let nl = rest
            .iter()
            .position(|b| *b == b'\n')
            .ok_or_else(|| bad("truncated header".into()))?;
        let header = std::str::from_utf8(&rest[..nl]).map_err(|_| bad("bad header".into()))?;
        pos += nl + 1;
        let parts: Vec<&str> = header.split(' ').collect();
        match parts.as_slice() {
            [_, "missing"] | [_, "ambiguous"] => {
                items.push(Err(GitError::MissingObject(id.clone())));
            }
            [got, kind, size] => {
                let size: usize = size
                    .parse()
                    .map_err(|_| bad(format!("bad size in {header:?}")))?;
                if pos + size + 1 > out.len() {
                    return Err(bad(format!("truncated object {got}")));
                }
                let data = out[pos..pos + size].to_vec();
                pos += size + 1;
                if *kind != "blob" {
                    items.push(Err(bad(format!("{got} is a {kind}, not a blob"))));
                } else if !got.eq_ignore_ascii_case(id.as_str()) {
                    return Err(bad(format!("asked for {id}, got {got}")));
                } else {
                    items.push(Ok(Blob {
                        id: id.clone(),
                        data,
                    }));
                }
            }
            _ => return Err(bad(format!("bad header {header:?}"))),
        }
    }
    Ok(items)
}

/// Parses `ls-tree -z` output: `<mode> SP <type> SP <id> TAB <path> NUL`.
pub(crate) fn parse_ls_tree(out: &[u8]) -> Result<Vec<TreeEntry>, GitError> {
    let bad = |d: String| GitError::parse("ls-tree", d);
    let mut entries = Vec::new();
    for rec in out.split(|b| *b == 0) {
        if rec.is_empty() {
            continue;
        }
        let tab = rec
            .iter()
            .position(|b| *b == b'\t')
            .ok_or_else(|| bad("missing tab".into()))?;
        let meta = std::str::from_utf8(&rec[..tab]).map_err(|_| bad("bad header".into()))?;
        let path = String::from_utf8(rec[tab + 1..].to_vec()).map_err(|_| {
            bad(format!(
                "non-UTF-8 path {}",
                String::from_utf8_lossy(&rec[tab + 1..])
            ))
        })?;
        let parts: Vec<&str> = meta.split(' ').collect();
        let [m, kind, id] = parts.as_slice() else {
            return Err(bad(format!("bad header {meta:?}")));
        };
        let m = u32::from_str_radix(m, 8).map_err(|_| bad(format!("bad mode {m:?}")))?;
        let kind = match *kind {
            "blob" => ObjectKind::Blob,
            "tree" => ObjectKind::Tree,
            "commit" => ObjectKind::Commit,
            other => return Err(bad(format!("unknown type {other:?}"))),
        };
        debug_assert!(kind != ObjectKind::Tree || m == mode::TREE);
        entries.push(TreeEntry {
            mode: m,
            kind,
            id: ObjectId::parse(id)?,
            path,
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_batch_output() {
        let a = ObjectId::parse(&"a".repeat(64)).unwrap();
        let b = ObjectId::parse(&"b".repeat(64)).unwrap();
        let c = ObjectId::parse(&"c".repeat(64)).unwrap();
        let mut out = Vec::new();
        out.extend(format!("{a} blob 6\nhello\n\n").bytes());
        out.extend(format!("{b} missing\n").bytes());
        out.extend(format!("{c} blob 0\n\n").bytes());
        let items = parse_batch(&[a.clone(), b.clone(), c.clone()], &out).unwrap();
        assert_eq!(items[0].as_ref().unwrap().data, b"hello\n");
        assert!(matches!(&items[1], Err(GitError::MissingObject(x)) if *x == b));
        assert_eq!(items[2].as_ref().unwrap().data, b"");
        assert!(
            parse_batch(
                std::slice::from_ref(&a),
                format!("{a} blob 9\nab\n").as_bytes()
            )
            .is_err()
        );
    }

    #[test]
    fn parses_ls_tree_output() {
        let id = "2cf8d83d9ee29543b34a87727421fdecb7e3f3a183d337639025de576db9ebb4";
        let out = format!("100644 blob {id}\tops/2026-12/a.json\0160000 commit {id}\tsub\0");
        let e = parse_ls_tree(out.as_bytes()).unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].mode, mode::REGULAR);
        assert_eq!(e[0].path, "ops/2026-12/a.json");
        assert_eq!(e[1].kind, ObjectKind::Commit);
    }
}
