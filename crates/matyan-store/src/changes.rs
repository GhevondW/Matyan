//! Change files on disk (format.md sections 3, 4.3 and 10; runtime.md sections 5 and 6).
//!
//! Every file under `<project dir>/ops/` is a change candidate, except names starting with `.`,
//! which are temp files and are ignored (reported in [`OpsListing::temp_files`]). A valid
//! change file sits exactly at `ops/<YYYY-MM>/<name>`; a file anywhere else under `ops/` is
//! invalid (`bad_path`), and so is a symlink or any other non-regular file. Relative paths use
//! `/` on every OS.
//!
//! - [`scan`] reads and validates only the files it does not already know ([`KnownChanges`]),
//!   which makes a refresh O(new files).
//! - [`validate_all`] reads and validates everything, for `matyan doctor` and index rebuilds.
//! - [`write_change`] writes one change atomically and idempotently.
//!
//! A project with any invalid file must not be opened: [`Scan::ensure_valid`].

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::hash::BuildHasher;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use matyan_core::layout::{self, OPS_DIR};
use matyan_core::validate::decode_change_file;
use matyan_core::{ChangeId, ChangeRecord, InvalidReason, ValidationError};

use crate::error::{Error, Result, io_err};
use crate::fsutil;

/// Temp files older than this are reported as stale by [`Scan::stale_temp_files`].
pub const STALE_TEMP_AGE: Duration = Duration::from_secs(3600);

/// The message for a file whose line endings git converted (runtime.md section 17).
pub const CRLF_HINT: &str = "line endings were converted by git; set core.autocrlf=false for \
                             this repo or keep the .gitattributes (* -text)";

/// What kind of directory entry a candidate is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// A regular file.
    File,
    /// A symbolic link (never followed; always invalid).
    Symlink,
    /// Anything else (FIFO, socket, device; always invalid).
    Other,
    /// A file whose name is not valid UTF-8 (always invalid).
    NonUtf8Name,
}

/// A change candidate: a file under `ops/` whose name does not start with `.`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpsFile {
    /// Relative to the project dir, with `/`: `ops/2026-12/<name>.json`.
    pub rel_path: String,
    /// The full path.
    pub path: PathBuf,
    pub kind: EntryKind,
}

impl OpsFile {
    /// The change ID in the file name, if the name has the shape of a change file name.
    pub fn name_id(&self) -> Option<ChangeId> {
        let name = self.rel_path.rsplit('/').next()?;
        let (_, id) = layout::split_file_name(name)?;
        ChangeId::parse(id).ok()
    }

    /// Whether the file sits at `ops/<YYYY-MM>/<name>` with the month matching the name's
    /// timestamp. Checked without reading, so a moved known file is still validated.
    fn in_its_month_dir(&self) -> bool {
        let parts: Vec<&str> = self.rel_path.split('/').collect();
        let [ops, month, name] = parts.as_slice() else {
            return false;
        };
        let stamp_month = name
            .get(0..6)
            .filter(|s| s.bytes().all(|c| c.is_ascii_digit()))
            .map(|s| format!("{}-{}", &s[0..4], &s[4..6]));
        *ops == OPS_DIR && stamp_month.as_deref() == Some(*month)
    }
}

/// A name under `ops/` that starts with `.`: a temp file of an atomic write (or a stray dotfile
/// such as `.DS_Store`). Readers ignore them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TempFile {
    pub rel_path: String,
    pub path: PathBuf,
    /// Time since its last modification, if known.
    pub age: Option<Duration>,
    pub is_dir: bool,
}

impl TempFile {
    /// Older than [`STALE_TEMP_AGE`]: left behind by a crash; `matyan doctor` reports it.
    pub fn is_stale(&self) -> bool {
        self.age.is_some_and(|a| a > STALE_TEMP_AGE)
    }

    /// A temp file of this crate's atomic write: `.<name>.tmp`.
    pub fn is_write_temp(&self) -> bool {
        !self.is_dir
            && self
                .rel_path
                .rsplit('/')
                .next()
                .is_some_and(|n| n.ends_with(".tmp"))
    }
}

/// Everything under `ops/`, sorted by relative path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpsListing {
    pub files: Vec<OpsFile>,
    pub temp_files: Vec<TempFile>,
}

/// A month directory under `ops/` and its modification time, for the refresh fast path
/// (runtime.md section 6, step 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthDir {
    /// `2026-12`.
    pub name: String,
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
}

/// A valid change read from disk.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedChange {
    /// Relative to the project dir, with `/`.
    pub rel_path: String,
    /// The validated change.
    pub record: ChangeRecord,
    /// The exact file bytes (the index keeps them to restore a lost file).
    pub bytes: Vec<u8>,
}

/// A change candidate that failed validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidFile {
    /// Relative to the project dir, with `/`.
    pub rel_path: String,
    pub reason: InvalidReason,
    pub detail: String,
    /// The file is valid once each CR LF becomes LF: git converted its line endings.
    pub crlf_converted: bool,
}

impl InvalidFile {
    /// The stable reason code: `crlf_converted`, or the [`InvalidReason`] code.
    pub fn code(&self) -> &'static str {
        if self.crlf_converted {
            "crlf_converted"
        } else {
            self.reason.code()
        }
    }

    fn new(rel_path: &str, reason: InvalidReason, detail: impl Into<String>) -> Self {
        InvalidFile {
            rel_path: rel_path.into(),
            reason,
            detail: detail.into(),
            crlf_converted: false,
        }
    }
}

impl fmt::Display for InvalidFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}: {}", self.rel_path, self.code(), self.detail)
    }
}

/// The result of [`scan`] or [`validate_all`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scan {
    /// Valid changes that were read, sorted by relative path.
    pub changes: Vec<LoadedChange>,
    /// Invalid candidates, sorted by relative path.
    pub invalid: Vec<InvalidFile>,
    /// Candidates skipped because they were already known.
    pub skipped: usize,
    /// Dotfiles under `ops/`, ignored.
    pub temp_files: Vec<TempFile>,
}

impl Scan {
    /// No invalid files.
    pub fn is_clean(&self) -> bool {
        self.invalid.is_empty()
    }

    /// [`Error::InvalidChanges`] (`E_INVALID_DATA`) if any file is invalid: the project must not
    /// be opened (format.md section 10).
    pub fn ensure_valid(&self) -> Result<()> {
        if self.is_clean() {
            Ok(())
        } else {
            Err(Error::InvalidChanges {
                files: self.invalid.clone(),
            })
        }
    }

    /// Temp files older than an hour, for `matyan doctor`.
    pub fn stale_temp_files(&self) -> impl Iterator<Item = &TempFile> {
        self.temp_files.iter().filter(|t| t.is_stale())
    }
}

/// Which candidates a [`scan`] may skip without reading.
///
/// Implemented for sets of change IDs, maps from change ID to relative path (which also catch a
/// known file renamed or moved), and sets of relative paths (the index's `changes.path`).
pub trait KnownChanges {
    /// Whether the file at `rel_path`, whose name carries `id`, was already read and validated.
    fn is_known(&self, id: &ChangeId, rel_path: &str) -> bool;
}

/// Nothing is known: read everything.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoneKnown;

impl KnownChanges for NoneKnown {
    fn is_known(&self, _: &ChangeId, _: &str) -> bool {
        false
    }
}

impl<S: BuildHasher> KnownChanges for HashSet<ChangeId, S> {
    fn is_known(&self, id: &ChangeId, _: &str) -> bool {
        self.contains(id)
    }
}

impl KnownChanges for BTreeSet<ChangeId> {
    fn is_known(&self, id: &ChangeId, _: &str) -> bool {
        self.contains(id)
    }
}

impl<S: BuildHasher> KnownChanges for HashMap<ChangeId, String, S> {
    fn is_known(&self, id: &ChangeId, rel_path: &str) -> bool {
        self.get(id).is_some_and(|p| p == rel_path)
    }
}

impl KnownChanges for BTreeMap<ChangeId, String> {
    fn is_known(&self, id: &ChangeId, rel_path: &str) -> bool {
        self.get(id).is_some_and(|p| p == rel_path)
    }
}

impl<S: BuildHasher> KnownChanges for HashSet<String, S> {
    fn is_known(&self, _: &ChangeId, rel_path: &str) -> bool {
        self.contains(rel_path)
    }
}

impl KnownChanges for BTreeSet<String> {
    fn is_known(&self, _: &ChangeId, rel_path: &str) -> bool {
        self.contains(rel_path)
    }
}

/// Lists everything under `<project dir>/ops/`. A missing `ops/` is an empty listing.
pub fn list_ops(project_dir: &Path) -> Result<OpsListing> {
    let mut listing = OpsListing::default();
    walk(&project_dir.join(OPS_DIR), OPS_DIR, &mut listing)?;
    sort(&mut listing);
    Ok(listing)
}

/// Lists only the given month directories (`["2026-12"]`) of `ops/`; missing ones are skipped.
/// Used by a refresh that saw only those directories change.
pub fn list_ops_months(project_dir: &Path, months: &[&str]) -> Result<OpsListing> {
    let mut listing = OpsListing::default();
    let ops = project_dir.join(OPS_DIR);
    for month in months {
        walk(
            &ops.join(month),
            &format!("{OPS_DIR}/{month}"),
            &mut listing,
        )?;
    }
    sort(&mut listing);
    Ok(listing)
}

/// The month directories under `ops/` (names not starting with `.`), with their mtimes, and the
/// mtime of `ops/` itself. A missing `ops/` gives `(None, [])`.
pub fn month_dirs(project_dir: &Path) -> Result<(Option<SystemTime>, Vec<MonthDir>)> {
    let ops = project_dir.join(OPS_DIR);
    let ops_modified = match fs::metadata(&ops) {
        Ok(m) => m.modified().ok(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((None, Vec::new())),
        Err(e) => return Err(io_err("read", &ops)(e)),
    };
    let mut dirs = Vec::new();
    for entry in read_dir(&ops)? {
        let entry = entry.map_err(io_err("list", &ops))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let meta = entry.metadata().map_err(io_err("read", &entry.path()))?;
        if name.starts_with('.') || !meta.is_dir() {
            continue;
        }
        dirs.push(MonthDir {
            name,
            path: entry.path(),
            modified: meta.modified().ok(),
        });
    }
    dirs.sort_by(|a, b| a.name.cmp(&b.name));
    Ok((ops_modified, dirs))
}

fn read_dir(dir: &Path) -> Result<fs::ReadDir> {
    fs::read_dir(dir).map_err(io_err("list", dir))
}

/// Adds the entries under `dir` (relative path `rel`) to `out`. A missing `dir` adds nothing.
fn walk(dir: &Path, rel: &str, out: &mut OpsListing) -> Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io_err("list", dir)(e)),
    };
    for entry in entries {
        let entry = entry.map_err(io_err("list", dir))?;
        let os_name = entry.file_name();
        let name = os_name.to_string_lossy();
        let rel_path = format!("{rel}/{name}");
        let path = entry.path();
        let ft = entry.file_type().map_err(io_err("read", &path))?;
        if name.starts_with('.') {
            out.temp_files.push(temp_file(rel_path, path, ft.is_dir()));
        } else if ft.is_dir() {
            walk(&path, &rel_path, out)?;
        } else {
            let kind = if os_name.to_str().is_none() {
                EntryKind::NonUtf8Name
            } else if ft.is_file() {
                EntryKind::File
            } else if ft.is_symlink() {
                EntryKind::Symlink
            } else {
                EntryKind::Other
            };
            out.files.push(OpsFile {
                rel_path,
                path,
                kind,
            });
        }
    }
    Ok(())
}

fn temp_file(rel_path: String, path: PathBuf, is_dir: bool) -> TempFile {
    let age = fs::symlink_metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok());
    TempFile {
        rel_path,
        path,
        age,
        is_dir,
    }
}

fn sort(listing: &mut OpsListing) {
    listing.files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    listing
        .temp_files
        .sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
}

/// Lists `ops/` and reads and validates every candidate that `known` does not already know.
///
/// A known candidate is still read if its name's month doesn't match its directory, or if its
/// change ID appears more than once in the listing, so a moved or duplicated file is caught.
pub fn scan<K: KnownChanges + ?Sized>(project_dir: &Path, known: &K) -> Result<Scan> {
    scan_listing(list_ops(project_dir)?, known)
}

/// [`scan`] over a listing the caller already made (for example with [`list_ops_months`]).
pub fn scan_listing<K: KnownChanges + ?Sized>(listing: OpsListing, known: &K) -> Result<Scan> {
    let duplicated = duplicated_ids(&listing.files);
    let mut scan = Scan {
        temp_files: listing.temp_files,
        ..Scan::default()
    };
    for file in &listing.files {
        if file.kind == EntryKind::File
            && file.in_its_month_dir()
            && let Some(id) = file.name_id()
            && !duplicated.contains(&id)
            && known.is_known(&id, &file.rel_path)
        {
            scan.skipped += 1;
            continue;
        }
        match read_candidate(file)? {
            Ok(change) => scan.changes.push(change),
            Err(bad) => scan.invalid.push(bad),
        }
    }
    Ok(scan)
}

/// Reads and validates every file under `ops/` (for `matyan doctor`, open and rebuilds).
pub fn validate_all(project_dir: &Path) -> Result<Scan> {
    scan(project_dir, &NoneKnown)
}

/// Change IDs that appear in more than one file name.
fn duplicated_ids(files: &[OpsFile]) -> HashSet<ChangeId> {
    let mut seen = HashSet::new();
    let mut dups = HashSet::new();
    for id in files.iter().filter_map(OpsFile::name_id) {
        if !seen.insert(id.clone()) {
            dups.insert(id);
        }
    }
    dups
}

/// Reads and validates one listed candidate. IO errors are errors; bad content is `Ok(Err)`.
fn read_candidate(file: &OpsFile) -> Result<Result<LoadedChange, InvalidFile>> {
    let not_regular = match file.kind {
        EntryKind::File => None,
        EntryKind::Symlink => Some("is a symbolic link, not a regular file"),
        EntryKind::Other => Some("is not a regular file"),
        EntryKind::NonUtf8Name => Some("has a file name that is not valid UTF-8"),
    };
    if let Some(why) = not_regular {
        return Ok(Err(InvalidFile::new(
            &file.rel_path,
            InvalidReason::BadPath,
            why,
        )));
    }
    let bytes = fs::read(&file.path).map_err(io_err("read the change file", &file.path))?;
    Ok(check_change_bytes(&file.rel_path, bytes))
}

/// Reads and validates the change file at `rel_path` (relative to the project dir, `/`).
/// `Ok(Err)` if the file is invalid; an error if it can't be read.
pub fn read_change(
    project_dir: &Path,
    rel_path: &str,
) -> Result<Result<LoadedChange, InvalidFile>> {
    let path = fsutil::join_rel(project_dir, rel_path);
    let meta = fs::symlink_metadata(&path).map_err(io_err("read the change file", &path))?;
    let kind = if meta.is_file() {
        EntryKind::File
    } else if meta.file_type().is_symlink() {
        EntryKind::Symlink
    } else {
        EntryKind::Other
    };
    read_candidate(&OpsFile {
        rel_path: rel_path.into(),
        path,
        kind,
    })
}

/// Validates change-file bytes at `rel_path` (format.md section 4.3), with CRLF detection. Pure:
/// the sync gate can use it on incoming blobs before they touch the disk.
pub fn check_change_bytes(rel_path: &str, bytes: Vec<u8>) -> Result<LoadedChange, InvalidFile> {
    match decode_change_file(rel_path, &bytes) {
        Ok(record) => Ok(LoadedChange {
            rel_path: rel_path.into(),
            record,
            bytes,
        }),
        Err(e) => Err(invalid_file(rel_path, &bytes, e)),
    }
}

fn invalid_file(rel_path: &str, bytes: &[u8], e: ValidationError) -> InvalidFile {
    let mut bad = InvalidFile::new(rel_path, e.reason, e.detail);
    if e.reason == InvalidReason::NotCanonical && is_crlf_converted(rel_path, bytes) {
        bad.crlf_converted = true;
        bad.detail = CRLF_HINT.into();
    }
    bad
}

/// Whether the bytes hold CR LF and become a valid change once each CR LF is LF.
fn is_crlf_converted(rel_path: &str, bytes: &[u8]) -> bool {
    if !bytes.windows(2).any(|w| w == b"\r\n") {
        return false;
    }
    let mut fixed = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
            i += 1;
            continue;
        }
        fixed.push(bytes[i]);
        i += 1;
    }
    decode_change_file(rel_path, &fixed).is_ok()
}

/// What [`write_change`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
    /// The file was written.
    Written,
    /// The file was already there with the same bytes (change files are content-addressed, so
    /// writing one twice is a no-op).
    AlreadyPresent,
}

/// Writes one change file atomically (runtime.md section 5, step 8). Call it under the write
/// lock.
///
/// `rel_path` and `bytes` come from [`matyan_core::validate::encode_valid`]; they are validated
/// again here with the reader's validator, and an invalid change is refused
/// ([`Error::InvalidChange`]). Then:
///
/// 1. `ops/<YYYY-MM>/` is created if missing, fsyncing its parent (Unix).
/// 2. `.<name>.tmp` is created (create-new; a stale one is removed first), written, `sync_all`ed.
/// 3. If `<name>` exists with identical bytes, the temp file is removed: [`WriteOutcome::AlreadyPresent`].
///    Other bytes: [`Error::ChangeCollision`] (the file on disk was modified).
/// 4. The temp file is renamed to `<name>` and the directory fsynced (Unix).
pub fn write_change(project_dir: &Path, rel_path: &str, bytes: &[u8]) -> Result<WriteOutcome> {
    decode_change_file(rel_path, bytes).map_err(|source| Error::InvalidChange {
        rel_path: rel_path.into(),
        source,
    })?;
    let path = fsutil::join_rel(project_dir, rel_path);
    let dir = fsutil::parent_dir(&path);
    // Fast path: rewriting a change that is already there costs no fsync.
    if let Some(existing) = fsutil::read_optional(&path)? {
        return compare_existing(&existing, bytes, &path);
    }
    fsutil::create_dir_durable(dir)?;
    let tmp = fsutil::write_temp(&path, bytes)?;
    if let Some(existing) = fsutil::read_optional(&path)? {
        let _ = fs::remove_file(&tmp);
        return compare_existing(&existing, bytes, &path);
    }
    fsutil::rename_into_place(&tmp, &path)?;
    fsutil::sync_dir(dir)?;
    Ok(WriteOutcome::Written)
}

fn compare_existing(existing: &[u8], bytes: &[u8], path: &Path) -> Result<WriteOutcome> {
    if existing == bytes {
        Ok(WriteOutcome::AlreadyPresent)
    } else {
        Err(Error::ChangeCollision {
            path: path.to_path_buf(),
        })
    }
}

/// Deletes the given temp files that are atomic-write leftovers (`.<name>.tmp`); other dotfiles
/// are left alone. Call it only under the write lock: then no other writer can own them
/// (runtime.md section 6, step 4). Returns how many were deleted.
pub fn remove_temp_files(files: &[TempFile]) -> Result<usize> {
    let mut removed = 0;
    for t in files.iter().filter(|t| t.is_write_temp()) {
        match fs::remove_file(&t.path) {
            Ok(()) => removed += 1,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_err("remove the temp file", &t.path)(e)),
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use matyan_core::model::{Actor, ActorKind, Change, Op};
    use matyan_core::validate::encode_valid;
    use matyan_core::{Hlc, TicketId};
    use std::collections::BTreeMap;

    /// 2026-12-20T00:00:00Z.
    const DEC_20: u64 = 1_797_724_800_000;

    fn change(n: u64) -> (String, Vec<u8>, ChangeRecord) {
        let c = Change {
            v: 1,
            hlc: Hlc::new(DEC_20 + n, 0),
            replica: "k3m9x2q7pa".parse().unwrap(),
            actor: Actor {
                kind: ActorKind::Human,
                name: "alice".into(),
                machine: "laptop".into(),
                model: None,
                session: None,
                extra: BTreeMap::new(),
            },
            seen: BTreeMap::new(),
            ops: vec![Op::Create {
                ticket: TicketId::parse("mt-7f3k9").unwrap(),
            }],
            extra: BTreeMap::new(),
        };
        encode_valid(&c).unwrap()
    }

    fn write_n(dir: &Path, n: u64) -> Vec<(String, ChangeRecord)> {
        (0..n)
            .map(|i| {
                let (rel, bytes, rec) = change(i);
                assert_eq!(
                    write_change(dir, &rel, &bytes).unwrap(),
                    WriteOutcome::Written
                );
                (rel, rec)
            })
            .collect()
    }

    fn put(dir: &Path, rel: &str, bytes: &[u8]) {
        let p = fsutil::join_rel(dir, rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, bytes).unwrap();
    }

    fn reasons(scan: &Scan) -> Vec<(String, &'static str)> {
        scan.invalid
            .iter()
            .map(|f| (f.rel_path.clone(), f.code()))
            .collect()
    }

    #[test]
    fn written_changes_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let written = write_n(dir.path(), 3);
        let scan = validate_all(dir.path()).unwrap();
        assert!(scan.is_clean());
        scan.ensure_valid().unwrap();
        assert_eq!(scan.changes.len(), 3);
        for (loaded, (rel, rec)) in scan.changes.iter().zip(&written) {
            assert_eq!(&loaded.rel_path, rel);
            assert_eq!(loaded.record.id, rec.id);
            assert!(loaded.rel_path.starts_with("ops/2026-12/"));
            assert_eq!(
                loaded.bytes,
                fs::read(fsutil::join_rel(dir.path(), rel)).unwrap()
            );
        }
        assert!(scan.temp_files.is_empty());
    }

    #[test]
    fn a_missing_ops_dir_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let scan = validate_all(&dir.path().join("nothing")).unwrap();
        assert_eq!(scan, Scan::default());
        assert_eq!(month_dirs(dir.path()).unwrap(), (None, Vec::new()));
    }

    #[test]
    fn scan_skips_known_ids() {
        let dir = tempfile::tempdir().unwrap();
        let written = write_n(dir.path(), 3);
        let ids: HashSet<ChangeId> = written[..2].iter().map(|(_, r)| r.id.clone()).collect();
        let scan = scan(dir.path(), &ids).unwrap();
        assert_eq!(scan.skipped, 2);
        assert_eq!(scan.changes.len(), 1);
        assert_eq!(scan.changes[0].record.id, written[2].1.id);

        let paths: BTreeSet<String> = written.iter().map(|(p, _)| p.clone()).collect();
        let none_new = super::scan(dir.path(), &paths).unwrap();
        assert_eq!((none_new.skipped, none_new.changes.len()), (3, 0));
    }

    #[test]
    fn a_moved_known_file_is_still_validated() {
        let dir = tempfile::tempdir().unwrap();
        let written = write_n(dir.path(), 1);
        let (rel, rec) = &written[0];
        let ids: BTreeSet<ChangeId> = [rec.id.clone()].into();
        // Same name in another month dir.
        let moved = rel.replace("2026-12", "2026-11");
        fs::create_dir_all(dir.path().join("ops/2026-11")).unwrap();
        fs::rename(
            fsutil::join_rel(dir.path(), rel),
            fsutil::join_rel(dir.path(), &moved),
        )
        .unwrap();
        let s = scan(dir.path(), &ids).unwrap();
        assert_eq!(reasons(&s), vec![(moved, "name_mismatch")]);
        // A copy next to the original: the duplicated ID forces both to be read.
        let written = write_n(dir.path(), 1);
        let (rel, rec) = &written[0];
        let stamp_moved = rel.replace("T000000000Z", "T000000001Z");
        fs::copy(
            fsutil::join_rel(dir.path(), rel),
            fsutil::join_rel(dir.path(), &stamp_moved),
        )
        .unwrap();
        let map: BTreeMap<ChangeId, String> = [(rec.id.clone(), rel.clone())].into();
        let s = scan(dir.path(), &map).unwrap();
        assert!(
            reasons(&s).contains(&(stamp_moved, "name_mismatch")),
            "{:?}",
            reasons(&s)
        );
    }

    #[test]
    fn invalid_files_are_reported_with_reasons() {
        let dir = tempfile::tempdir().unwrap();
        let (rel, bytes, _) = change(1);
        let text = String::from_utf8(bytes.clone()).unwrap();

        // Tampered: same name, edited content.
        put(
            dir.path(),
            &rel,
            text.replace("alice", "mallory").as_bytes(),
        );
        // CRLF-converted.
        let (rel2, bytes2, _) = change(2);
        put(
            dir.path(),
            &rel2,
            &String::from_utf8(bytes2)
                .unwrap()
                .replace('\n', "\r\n")
                .into_bytes(),
        );
        // Wrong name: a timestamp that doesn't match the HLC.
        let (rel3, bytes3, _) = change(3);
        let wrong = rel3.replace("T000000003Z", "T000000009Z");
        put(dir.path(), &wrong, &bytes3);
        // Wrong places.
        put(dir.path(), "ops/loose.json", &bytes);
        put(dir.path(), "ops/2026-12/README", b"notes\n");
        put(dir.path(), "ops/2026-12/deeper/x.json", &bytes);

        let scan = validate_all(dir.path()).unwrap();
        let mut got = reasons(&scan);
        got.sort();
        let mut want = vec![
            (rel.clone(), "id_mismatch"),
            (rel2.clone(), "crlf_converted"),
            (wrong, "name_mismatch"),
            ("ops/loose.json".to_string(), "bad_path"),
            ("ops/2026-12/README".to_string(), "bad_path"),
            ("ops/2026-12/deeper/x.json".to_string(), "bad_path"),
        ];
        want.sort();
        assert_eq!(got, want);
        let crlf = scan.invalid.iter().find(|f| f.crlf_converted).unwrap();
        assert!(crlf.detail.contains("core.autocrlf=false"));

        let err = scan.ensure_valid().unwrap_err();
        assert_eq!(err.code(), "E_INVALID_DATA");
        let msg = err.to_string();
        assert!(
            msg.starts_with("6 invalid change files under ops/"),
            "{msg}"
        );
        assert!(msg.contains("... and 1 more"), "{msg}");
    }

    #[test]
    fn dotfiles_are_ignored_and_stale_ones_reported() {
        let dir = tempfile::tempdir().unwrap();
        write_n(dir.path(), 1);
        put(dir.path(), "ops/2026-12/.half.json.tmp", b"{\"partial");
        put(dir.path(), "ops/.DS_Store", b"junk");
        put(dir.path(), "ops/2026-12/.old.json.tmp", b"x");
        let old = SystemTime::now() - Duration::from_secs(2 * 3600);
        fs::File::options()
            .write(true)
            .open(dir.path().join("ops/2026-12/.old.json.tmp"))
            .unwrap()
            .set_modified(old)
            .unwrap();

        let scan = validate_all(dir.path()).unwrap();
        assert!(scan.is_clean(), "{:?}", scan.invalid);
        assert_eq!(scan.changes.len(), 1);
        assert_eq!(scan.temp_files.len(), 3);
        let stale: Vec<&str> = scan
            .stale_temp_files()
            .map(|t| t.rel_path.as_str())
            .collect();
        assert_eq!(stale, vec!["ops/2026-12/.old.json.tmp"]);

        assert_eq!(remove_temp_files(&scan.temp_files).unwrap(), 2);
        assert!(dir.path().join("ops/.DS_Store").exists());
        assert_eq!(validate_all(dir.path()).unwrap().temp_files.len(), 1);
    }

    #[test]
    fn writing_is_idempotent_and_refuses_bad_input() {
        let dir = tempfile::tempdir().unwrap();
        let (rel, bytes, _) = change(5);
        assert_eq!(
            write_change(dir.path(), &rel, &bytes).unwrap(),
            WriteOutcome::Written
        );
        assert_eq!(
            write_change(dir.path(), &rel, &bytes).unwrap(),
            WriteOutcome::AlreadyPresent
        );
        let month = dir.path().join("ops/2026-12");
        let names: Vec<_> = fs::read_dir(&month)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1, "no temp file is left: {names:?}");

        // A change whose bytes don't match its name is refused before anything is written.
        let (rel2, _, _) = change(6);
        let err = write_change(dir.path(), &rel2, &bytes).unwrap_err();
        assert!(matches!(err, Error::InvalidChange { .. }), "{err}");
        assert!(!fsutil::join_rel(dir.path(), &rel2).exists());

        // The file on disk was modified: writing the real bytes again is a collision.
        fs::write(fsutil::join_rel(dir.path(), &rel), b"tampered\n").unwrap();
        let err = write_change(dir.path(), &rel, &bytes).unwrap_err();
        assert!(matches!(err, Error::ChangeCollision { .. }), "{err}");
    }

    #[test]
    fn a_stale_temp_file_does_not_block_a_write() {
        let dir = tempfile::tempdir().unwrap();
        let (rel, bytes, _) = change(7);
        let path = fsutil::join_rel(dir.path(), &rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(fsutil::temp_path_for(&path), b"partial").unwrap();
        assert_eq!(
            write_change(dir.path(), &rel, &bytes).unwrap(),
            WriteOutcome::Written
        );
        assert!(!fsutil::temp_path_for(&path).exists());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn month_listing_and_read_change() {
        let dir = tempfile::tempdir().unwrap();
        let (rel, bytes, rec) = change(1);
        write_change(dir.path(), &rel, &bytes).unwrap();
        let mut c = change(2).2.change;
        c.hlc = Hlc::new(DEC_20 - 86_400_000 * 30, 0);
        let (rel_nov, bytes_nov, _) = encode_valid(&c).unwrap();
        write_change(dir.path(), &rel_nov, &bytes_nov).unwrap();

        let (ops_mtime, months) = month_dirs(dir.path()).unwrap();
        assert!(ops_mtime.is_some());
        let names: Vec<&str> = months.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["2026-11", "2026-12"]);

        let dec = list_ops_months(dir.path(), &["2026-12", "2027-01"]).unwrap();
        assert_eq!(dec.files.len(), 1);
        let s = scan_listing(dec, &NoneKnown).unwrap();
        assert_eq!(s.changes[0].rel_path, rel);

        let loaded = read_change(dir.path(), &rel).unwrap().unwrap();
        assert_eq!(loaded.record.id, rec.id);
        fs::write(fsutil::join_rel(dir.path(), &rel), b"{}\n").unwrap();
        assert_eq!(
            read_change(dir.path(), &rel).unwrap().unwrap_err().code(),
            "id_mismatch"
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_invalid_and_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let (rel, bytes, _) = change(1);
        let outside = dir.path().join("outside.json");
        fs::write(&outside, &bytes).unwrap();
        let link = fsutil::join_rel(dir.path(), &rel);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let scan = validate_all(dir.path()).unwrap();
        assert_eq!(reasons(&scan), vec![(rel, "bad_path")]);
        assert!(scan.invalid[0].detail.contains("symbolic link"));
    }
}
