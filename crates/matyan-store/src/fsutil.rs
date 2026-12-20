//! File-system helpers: atomic writes, directory fsync, canonical paths, `/`-separated relative
//! paths and UTC timestamps.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use matyan_core::hlc::DateTime;

use crate::error::{Error, Result, io_err};

/// What an "ensure this file exists" helper did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    /// The file was missing and has been written.
    Created,
    /// The file already had exactly the wanted content.
    Unchanged,
    /// The file exists with other content and was left alone (it may be the user's own file).
    KeptExisting,
}

/// Writes `bytes` to `path` atomically and durably, replacing any existing file.
///
/// The bytes go to a temp file `.<name>.tmp` in the same directory (created with create-new
/// semantics; a stale leftover is removed and the creation retried once), which is flushed with
/// `sync_all`, renamed over `path`, and then the directory is fsynced on Unix (runtime.md
/// section 5, step 8). Readers that ignore dotfiles never see a partial file. The parent directory
/// must exist.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = write_temp(path, bytes)?;
    rename_into_place(&tmp, path)?;
    sync_dir(parent_dir(path))
}

/// The directory that holds `path` (`.` for a bare file name).
pub(crate) fn parent_dir(path: &Path) -> &Path {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
}

/// The temp file used to write `path`: `.<name>.tmp` in the same directory.
pub fn temp_path_for(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    parent_dir(path).join(format!(".{name}.tmp"))
}

/// Creates the temp file for `path` with create-new semantics, writes `bytes` and syncs it.
/// Returns the temp path. On failure the temp file is removed.
pub(crate) fn write_temp(path: &Path, bytes: &[u8]) -> Result<PathBuf> {
    let tmp = temp_path_for(path);
    let mut file = create_new_retrying(&tmp)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(io_err("write", &tmp));
    drop(file);
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(tmp)
}

/// `create_new`; if the file exists (a stale leftover of a crash), removes it and retries once.
fn create_new_retrying(path: &Path) -> Result<File> {
    let open = || OpenOptions::new().write(true).create_new(true).open(path);
    match open() {
        Ok(f) => Ok(f),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            fs::remove_file(path).map_err(io_err("remove the stale temp file", path))?;
            open().map_err(io_err("create", path))
        }
        Err(e) => Err(io_err("create", path)(e)),
    }
}

/// Renames `tmp` to `path`; removes `tmp` if that fails.
pub(crate) fn rename_into_place(tmp: &Path, path: &Path) -> Result<()> {
    fs::rename(tmp, path).map_err(|e| {
        let _ = fs::remove_file(tmp);
        io_err("rename a temp file to", path)(e)
    })
}

/// Fsyncs a directory so a rename or a new entry in it survives a power loss. Unix only; on
/// Windows there is no directory fsync and this does nothing. `EINVAL` and `ENOTSUP` (file
/// systems that cannot sync directories) are ignored.
pub fn sync_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        let result = File::open(dir).and_then(|d| d.sync_all());
        match result {
            Ok(()) => Ok(()),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
                ) =>
            {
                Ok(())
            }
            Err(e) => Err(io_err("sync the directory", dir)(e)),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// Creates `dir` and any missing parents, fsyncing the parent of each directory it creates, so
/// the new entries are durable (runtime.md section 5, step 8.1).
pub fn create_dir_durable(dir: &Path) -> Result<()> {
    if dir.as_os_str().is_empty() || dir.is_dir() {
        return Ok(());
    }
    if let Some(parent) = dir.parent() {
        create_dir_durable(parent)?;
    }
    match fs::create_dir(dir) {
        Ok(()) => sync_dir(parent_dir(dir)),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => Ok(()),
        Err(e) => Err(io_err("create the directory", dir)(e)),
    }
}

/// `fs::create_dir_all` with this crate's error.
pub(crate) fn create_dir_all(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).map_err(io_err("create the directory", dir))
}

/// Writes `contents` to `path` (atomically) only if the file does not exist yet.
pub(crate) fn ensure_file(path: &Path, contents: &[u8]) -> Result<FileStatus> {
    match read_optional(path)? {
        Some(existing) if existing == contents => Ok(FileStatus::Unchanged),
        Some(_) => Ok(FileStatus::KeptExisting),
        None => {
            write_atomic(path, contents)?;
            Ok(FileStatus::Created)
        }
    }
}

/// Reads a file, or `None` if it does not exist.
pub(crate) fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_err("read", path)(e)),
    }
}

/// Reads a UTF-8 text file, or `None` if it does not exist.
pub(crate) fn read_text_optional(path: &Path) -> Result<Option<String>> {
    match read_optional(path)? {
        None => Ok(None),
        Some(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| Error::Config {
                path: path.to_path_buf(),
                message: "is not valid UTF-8".into(),
            }),
    }
}

/// The canonical absolute form of an existing path: symlinks resolved, and on Windows without the
/// `\\?\` prefix when the path doesn't need it (runtime.md section 4, step 2).
pub fn canonicalize(path: &Path) -> Result<PathBuf> {
    let canonical = fs::canonicalize(path).map_err(io_err("resolve the path", path))?;
    Ok(strip_verbatim(canonical))
}

/// Canonicalizes `path` if it exists. Otherwise canonicalizes its longest existing ancestor and
/// appends the missing components, so the result is the same before and after the path is
/// created (a location key must not change when the data dir appears). If no ancestor can be
/// resolved that way, the path is made absolute without touching the disk.
pub(crate) fn canonical_or_absolute(path: &Path) -> Result<PathBuf> {
    if path.exists() {
        return canonicalize(path);
    }
    let absolute = std::path::absolute(path).map_err(io_err("resolve the path", path))?;
    let mut missing = Vec::new();
    let mut base = absolute.as_path();
    while !base.exists() {
        match (base.parent(), base.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name.to_os_string());
                base = parent;
            }
            // Nothing exists, or a `..` follows a missing component.
            _ => return Ok(absolute),
        }
    }
    let mut out = canonicalize(base)?;
    for name in missing.iter().rev() {
        out.push(name);
    }
    Ok(out)
}

#[cfg(windows)]
fn strip_verbatim(path: PathBuf) -> PathBuf {
    // `\\?\C:\x` -> `C:\x`; UNC and other verbatim forms are kept as they are.
    if let Some(s) = path.to_str()
        && let Some(rest) = s.strip_prefix(r"\\?\")
    {
        let b = rest.as_bytes();
        if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' {
            return PathBuf::from(rest);
        }
    }
    path
}

#[cfg(not(windows))]
fn strip_verbatim(path: PathBuf) -> PathBuf {
    path
}

/// Joins a `/`-separated relative path onto `base`, using the OS separator. Empty and `.`
/// segments are skipped; `..` is kept, so the OS resolves it.
pub fn join_rel(base: &Path, rel: &str) -> PathBuf {
    let mut out = base.to_path_buf();
    for seg in rel.split('/').filter(|s| !s.is_empty() && *s != ".") {
        out.push(seg);
    }
    out
}

/// [`join_rel`] for a relative path that comes from data, such as a path in a git tree: it
/// refuses ([`Error::UnsafePath`]) any path that could name a file outside `base`, or one file
/// in several ways. Refused: an empty, `.` or `..` segment (so also a leading or trailing `/`),
/// a `\`, a NUL, and a segment that starts with a drive prefix such as `C:` (on Windows,
/// joining one replaces the whole path). The empty string is `base` itself, as for the
/// project directory at the root of a branch.
pub fn join_rel_checked(base: &Path, rel: &str) -> Result<PathBuf> {
    let refuse = |reason: &'static str| Error::UnsafePath {
        rel_path: rel.to_string(),
        reason,
    };
    if rel.is_empty() {
        return Ok(base.to_path_buf());
    }
    if rel.contains('\\') {
        return Err(refuse("it contains `\\`"));
    }
    if rel.contains('\0') {
        return Err(refuse("it contains a NUL character"));
    }
    let mut out = base.to_path_buf();
    for seg in rel.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(refuse("it has an empty, `.` or `..` segment"));
        }
        if has_drive_prefix(seg) {
            return Err(refuse("it has a segment with a drive prefix such as `C:`"));
        }
        out.push(seg);
    }
    Ok(out)
}

/// Whether `s` starts with a Windows drive prefix: an ASCII letter and `:`.
pub(crate) fn has_drive_prefix(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// A path as a string for records and messages (lossy for non-UTF-8 paths).
pub(crate) fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Milliseconds since the Unix epoch, now.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// RFC 3339 UTC with milliseconds: `2026-12-20T10:00:01.123Z`.
pub fn format_utc(ms: u64) -> String {
    let d = DateTime::from_ms(ms);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        d.year, d.month, d.day, d.hour, d.minute, d.second, d.millis
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f.txt");
        write_atomic(&path, b"one").unwrap();
        write_atomic(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert!(!temp_path_for(&path).exists());
    }

    #[test]
    fn a_stale_temp_file_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f.txt");
        fs::write(temp_path_for(&path), b"partial").unwrap();
        write_atomic(&path, b"whole").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"whole");
        assert!(!temp_path_for(&path).exists());
    }

    #[test]
    fn temp_names_are_dotfiles_in_the_same_dir() {
        let p = Path::new("/a/b/name.json");
        assert_eq!(temp_path_for(p), Path::new("/a/b/.name.json.tmp"));
    }

    #[test]
    fn create_dir_durable_makes_parents() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("a/b/c");
        create_dir_durable(&deep).unwrap();
        assert!(deep.is_dir());
        create_dir_durable(&deep).unwrap();
    }

    #[test]
    fn ensure_file_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".gitignore");
        assert_eq!(ensure_file(&path, b"*\n").unwrap(), FileStatus::Created);
        assert_eq!(ensure_file(&path, b"*\n").unwrap(), FileStatus::Unchanged);
        fs::write(&path, b"mine\n").unwrap();
        assert_eq!(
            ensure_file(&path, b"*\n").unwrap(),
            FileStatus::KeptExisting
        );
        assert_eq!(fs::read(&path).unwrap(), b"mine\n");
    }

    #[test]
    fn join_rel_uses_os_separators() {
        let base = Path::new("base");
        assert_eq!(
            join_rel(base, "ops/2026-12/x.json"),
            base.join("ops").join("2026-12").join("x.json")
        );
        assert_eq!(join_rel(base, "."), base);
        assert_eq!(join_rel(base, "./a//b/"), base.join("a").join("b"));
    }

    #[test]
    fn join_rel_checked_refuses_paths_that_could_leave_the_base() {
        let base = Path::new("base");
        assert_eq!(
            join_rel_checked(base, "web/ops/2026-12/x.json").unwrap(),
            base.join("web").join("ops").join("2026-12").join("x.json")
        );
        assert_eq!(join_rel_checked(base, "").unwrap(), base, "the root");
        for bad in [
            "../../x/ops/2026-12/y.json",
            "a/../../x",
            "..",
            ".",
            "./ops/x",
            "ops//x",
            "/etc/x",
            "ops/x/",
            "ops\\..\\x",
            "C:/x",
            "c:x",
            "ops/C:/x",
            "ops/D:evil",
            "ops/x\0y",
        ] {
            let err = join_rel_checked(base, bad).unwrap_err();
            assert!(
                matches!(&err, Error::UnsafePath { rel_path, .. } if rel_path == bad),
                "{bad:?}: {err}"
            );
            assert_eq!(err.code(), "E_INVALID_DATA");
        }
    }

    #[test]
    fn a_missing_path_resolves_like_it_will_once_created() {
        let dir = tempfile::tempdir().unwrap();
        let code = dir.path().join("code");
        fs::create_dir_all(&code).unwrap();
        // `code/../tracker/x` before and after `tracker/x` exists.
        let p = code.join("..").join("tracker").join("x");
        let before = canonical_or_absolute(&p).unwrap();
        fs::create_dir_all(&p).unwrap();
        let after = canonical_or_absolute(&p).unwrap();
        assert_eq!(before, after);
        assert_eq!(
            after,
            canonicalize(dir.path()).unwrap().join("tracker").join("x")
        );
    }

    #[test]
    fn utc_format() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(format_utc(1_797_760_801_123), "2026-12-20T10:00:01.123Z");
    }
}
