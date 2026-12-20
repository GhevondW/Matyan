//! The manifest `.matyan.toml` (format.md section 2) and its discovery (runtime.md section 3).
//!
//! ```toml
//! matyan = 1                    # manifest format version
//! project = "matyan"            # project ID
//! prefix = "mt"                 # ticket ID prefix
//! data = "branch:matyan-data"   # where the data lives
//! ```
//!
//! Unknown keys are kept in [`Manifest::extra`] and written back when the manifest is rewritten.
//! Comments are not kept: a rewrite writes the four known keys first, then the unknown ones.

use std::fmt;
use std::path::{Path, PathBuf};

use matyan_core::ids;

use crate::error::{Error, Result, io_err};
use crate::fsutil;

/// The manifest's file name.
pub const MANIFEST_FILE_NAME: &str = ".matyan.toml";
/// The manifest format version this crate reads and writes.
pub const MANIFEST_VERSION: i64 = 1;
/// The default data branch of `matyan init`.
pub const DEFAULT_BRANCH: &str = "matyan-data";

const KNOWN_KEYS: [&str; 4] = ["matyan", "project", "prefix", "data"];

/// Where a project's data lives: the manifest's `data` value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DataLocation {
    /// `branch:<name>`: an orphan branch of the repo that holds the manifest.
    Branch { name: String },
    /// `repo:<url>#<path>`: the directory `<path>` in a separate data repo. The URL is everything
    /// before the last `#`.
    Repo { url: String, path: String },
    /// `dir:<path>`: a plain directory relative to the manifest's directory. No sync.
    Dir { path: String },
}

impl DataLocation {
    /// Parses and checks a `data` value.
    pub fn parse(value: &str) -> Result<Self> {
        let bad = |message: String| invalid_key("data", message);
        if let Some(name) = value.strip_prefix("branch:") {
            check_branch_name(name).map_err(bad)?;
            Ok(DataLocation::Branch { name: name.into() })
        } else if let Some(rest) = value.strip_prefix("repo:") {
            let (url, path) = rest.rsplit_once('#').ok_or_else(|| {
                bad(format!(
                    "{value:?} has no `#<path>`; write `repo:<url>#<path>`, with `#.` for the \
                     repo's root"
                ))
            })?;
            check_repo_url(url).map_err(bad)?;
            check_repo_path(path).map_err(bad)?;
            Ok(DataLocation::Repo {
                url: url.into(),
                path: path.into(),
            })
        } else if let Some(path) = value.strip_prefix("dir:") {
            check_dir_path(path).map_err(bad)?;
            Ok(DataLocation::Dir { path: path.into() })
        } else {
            Err(bad(format!(
                "{value:?} must start with `branch:`, `repo:` or `dir:`"
            )))
        }
    }

    /// `"branch"`, `"repo"` or `"dir"`.
    pub fn kind(&self) -> &'static str {
        match self {
            DataLocation::Branch { .. } => "branch",
            DataLocation::Repo { .. } => "repo",
            DataLocation::Dir { .. } => "dir",
        }
    }
}

impl fmt::Display for DataLocation {
    /// The manifest form, exactly as parsed: `branch:<name>`, `repo:<url>#<path>`, `dir:<path>`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DataLocation::Branch { name } => write!(f, "branch:{name}"),
            DataLocation::Repo { url, path } => write!(f, "repo:{url}#{path}"),
            DataLocation::Dir { path } => write!(f, "dir:{path}"),
        }
    }
}

impl std::str::FromStr for DataLocation {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

/// A parsed, checked manifest. The format version is always [`MANIFEST_VERSION`].
#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    /// The project ID: `^[a-z0-9][a-z0-9-]{0,39}$`.
    pub project: String,
    /// The ticket ID prefix: `^[a-z][a-z0-9]{0,7}$`.
    pub prefix: String,
    /// Where the data lives.
    pub data: DataLocation,
    /// Unknown keys, kept for rewriting. Known keys placed here are ignored when writing.
    pub extra: toml::Table,
}

impl Manifest {
    /// A new manifest with no unknown keys. Checks `project` and `prefix`.
    pub fn new(project: &str, prefix: &str, data: DataLocation) -> Result<Self> {
        let m = Manifest {
            project: project.into(),
            prefix: prefix.into(),
            data,
            extra: toml::Table::new(),
        };
        m.validate()?;
        Ok(m)
    }

    /// Parses manifest text. Errors name the file `.matyan.toml`; [`Manifest::load`] names the
    /// real path.
    pub fn parse(text: &str) -> Result<Self> {
        let mut table: toml::Table =
            text.parse()
                .map_err(|e: toml::de::Error| Error::ManifestSyntax {
                    path: PathBuf::from(MANIFEST_FILE_NAME),
                    message: e.to_string(),
                })?;
        check_version(table.remove("matyan"))?;
        let project = take_string(&mut table, "project")?;
        let prefix = take_string(&mut table, "prefix")?;
        let data = DataLocation::parse(&take_string(&mut table, "data")?)?;
        let m = Manifest {
            project,
            prefix,
            data,
            extra: table,
        };
        m.validate()?;
        Ok(m)
    }

    /// Reads and parses the manifest at `path`.
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(io_err("read the manifest", path))?;
        Self::parse(&text).map_err(|e| relabel(e, path))
    }

    /// Checks `project` and `prefix` (the data location is checked when it is parsed).
    pub fn validate(&self) -> Result<()> {
        if !ids::is_project_id(&self.project) {
            return Err(invalid_key(
                "project",
                format!(
                    "{:?} must match ^[a-z0-9][a-z0-9-]{{0,39}}$ (lowercase letters, digits and \
                     `-`, at most 40)",
                    self.project
                ),
            ));
        }
        if !ids::is_prefix(&self.prefix) {
            return Err(invalid_key(
                "prefix",
                format!(
                    "{:?} must match ^[a-z][a-z0-9]{{0,7}}$ (a lowercase letter, then up to 7 \
                     lowercase letters or digits)",
                    self.prefix
                ),
            ));
        }
        Ok(())
    }

    /// The manifest as TOML: the four known keys, then the unknown ones.
    pub fn to_toml(&self) -> Result<String> {
        self.validate()?;
        let quote = |s: &str| toml::Value::String(s.to_string()).to_string();
        let mut out = format!(
            "matyan = {MANIFEST_VERSION}\nproject = {}\nprefix = {}\ndata = {}\n",
            quote(&self.project),
            quote(&self.prefix),
            quote(&self.data.to_string())
        );
        let mut extra = self.extra.clone();
        for key in KNOWN_KEYS {
            extra.remove(key);
        }
        if !extra.is_empty() {
            let rest = toml::to_string(&extra).map_err(|e| Error::ManifestInvalid {
                path: PathBuf::from(MANIFEST_FILE_NAME),
                key: "(unknown keys)".into(),
                message: format!("cannot be written back: {e}"),
            })?;
            out.push_str(&rest);
        }
        Ok(out)
    }

    /// Writes the manifest to `path` atomically (temp file and rename), replacing any file there.
    pub fn write(&self, path: &Path) -> Result<()> {
        let text = self.to_toml().map_err(|e| relabel(e, path))?;
        fsutil::write_atomic(path, text.as_bytes())
    }
}

/// A manifest and the canonical absolute path of its file.
#[derive(Debug, Clone, PartialEq)]
pub struct ManifestFile {
    /// The manifest file, canonical (symlinks resolved, absolute).
    pub path: PathBuf,
    pub manifest: Manifest,
}

impl ManifestFile {
    /// Loads the manifest at `path` and canonicalizes the path.
    pub fn load(path: &Path) -> Result<Self> {
        let manifest = Manifest::load(path)?;
        Ok(ManifestFile {
            path: fsutil::canonicalize(path)?,
            manifest,
        })
    }

    /// The directory that holds the manifest (the "manifest dir").
    pub fn dir(&self) -> &Path {
        fsutil::parent_dir(&self.path)
    }

    /// Writes the manifest back to its file, keeping unknown keys.
    pub fn save(&self) -> Result<()> {
        self.manifest.write(&self.path)
    }
}

/// Finds the project's manifest (runtime.md section 3).
///
/// - With `override_path` (the engine passes `MATYAN_MANIFEST`), that file is used, with no
///   walk-up. A relative path is taken relative to `start`. If it is not a file:
///   [`Error::ManifestOverrideMissing`].
/// - Otherwise the search walks up from `start` (made canonical) to the filesystem root, and the
///   first directory holding a regular file `.matyan.toml` wins. None: [`Error::ManifestNotFound`].
///
/// The manifest is then parsed and checked; a `matyan` version above 1 is refused.
pub fn discover(start: &Path, override_path: Option<&Path>) -> Result<ManifestFile> {
    if let Some(p) = override_path.filter(|p| !p.as_os_str().is_empty()) {
        let path = start.join(p);
        if !path.is_file() {
            return Err(Error::ManifestOverrideMissing { path });
        }
        return ManifestFile::load(&path);
    }
    let start = fsutil::canonicalize(start)?;
    for dir in start.ancestors() {
        let candidate = dir.join(MANIFEST_FILE_NAME);
        if candidate.is_file() {
            return ManifestFile::load(&candidate);
        }
    }
    Err(Error::ManifestNotFound { start })
}

fn invalid_key(key: &str, message: String) -> Error {
    Error::ManifestInvalid {
        path: PathBuf::from(MANIFEST_FILE_NAME),
        key: key.into(),
        message,
    }
}

/// Replaces the placeholder path in a manifest error with the real one.
fn relabel(e: Error, real: &Path) -> Error {
    let real = real.to_path_buf();
    match e {
        Error::ManifestSyntax { message, .. } => Error::ManifestSyntax {
            path: real,
            message,
        },
        Error::ManifestInvalid { key, message, .. } => Error::ManifestInvalid {
            path: real,
            key,
            message,
        },
        Error::ManifestTooNew { version, .. } => Error::ManifestTooNew {
            path: real,
            version,
        },
        other => other,
    }
}

fn check_version(value: Option<toml::Value>) -> Result<()> {
    match value {
        None => Err(invalid_key(
            "matyan",
            "is required (the manifest version, 1)".into(),
        )),
        Some(toml::Value::Integer(v)) if v == MANIFEST_VERSION => Ok(()),
        Some(toml::Value::Integer(v)) if v > MANIFEST_VERSION => Err(Error::ManifestTooNew {
            path: PathBuf::from(MANIFEST_FILE_NAME),
            version: v,
        }),
        Some(toml::Value::Integer(v)) => Err(invalid_key(
            "matyan",
            format!("is {v}; the manifest version is 1"),
        )),
        Some(other) => Err(invalid_key(
            "matyan",
            format!("must be the integer 1, not {other}"),
        )),
    }
}

fn take_string(table: &mut toml::Table, key: &str) -> Result<String> {
    match table.remove(key) {
        Some(toml::Value::String(s)) => Ok(s),
        Some(other) => Err(invalid_key(key, format!("must be a string, not {other}"))),
        None => Err(invalid_key(key, "is required".into())),
    }
}

fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

/// A git branch name, by the rules of `git check-ref-format --branch`.
fn check_branch_name(name: &str) -> Result<(), String> {
    let bad = |why: &str| Err(format!("branch name {name:?} {why}"));
    if name.is_empty() {
        return bad("is empty; the default is `matyan-data`");
    }
    if name == "@" || name == "HEAD" || name.starts_with('-') {
        return bad("is not allowed as a branch name");
    }
    if has_control(name) || name.contains([' ', '~', '^', ':', '?', '*', '[', '\\']) {
        return bad("contains a space, a control character or one of ~ ^ : ? * [ \\");
    }
    if name.contains("..") || name.contains("@{") || name.contains("//") {
        return bad("contains `..`, `@{` or `//`");
    }
    if name.starts_with('/') || name.ends_with('/') || name.ends_with('.') {
        return bad("starts or ends with `/`, or ends with `.`");
    }
    if name
        .split('/')
        .any(|c| c.starts_with('.') || c.ends_with(".lock"))
    {
        return bad("has a component that starts with `.` or ends with `.lock`");
    }
    Ok(())
}

/// A data repo URL. Besides being non-empty, it must not look like a git option and must not use
/// the `ext::` or `fd::` transports, which run commands; the manifest may come from anyone.
fn check_repo_url(url: &str) -> Result<(), String> {
    if url.is_empty() {
        return Err("has an empty URL before `#`".into());
    }
    if has_control(url) {
        return Err("has a control character in its URL".into());
    }
    if url.starts_with('-') {
        return Err(format!("URL {url:?} starts with `-`"));
    }
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("ext::") || lower.starts_with("fd::") {
        return Err(format!(
            "URL {url:?} uses a git transport that runs commands"
        ));
    }
    Ok(())
}

/// True for `/x`, `\x` and Windows drive paths like `C:x`.
fn looks_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    path.starts_with('/') || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

/// Shared rules for repo and dir paths: non-empty, relative, `/` separators.
fn check_relative(path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("has an empty path; use `.` for the root".into());
    }
    if has_control(path) {
        return Err(format!("path {path:?} has a control character"));
    }
    if path.contains('\\') {
        return Err(format!("path {path:?} must use `/` as the separator"));
    }
    // A later segment with a drive prefix (`a/C:/x`) would replace the whole path on Windows.
    if looks_absolute(path) || path.split('/').any(fsutil::has_drive_prefix) {
        return Err(format!("path {path:?} must be relative"));
    }
    Ok(())
}

/// The `<path>` of `repo:<url>#<path>`: relative, `/`, no `..` segment; may be `.`.
fn check_repo_path(path: &str) -> Result<(), String> {
    check_relative(path)?;
    if path.split('/').any(|s| s == "..") {
        return Err(format!("path {path:?} must not contain a `..` segment"));
    }
    Ok(())
}

/// The `<path>` of `dir:<path>`: relative to the manifest's directory, `/` separators.
fn check_dir_path(path: &str) -> Result<(), String> {
    check_relative(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const BASIC: &str =
        "matyan = 1\nproject = \"matyan\"\nprefix = \"mt\"\ndata = \"branch:matyan-data\"\n";

    fn reason(text: &str) -> String {
        Manifest::parse(text).unwrap_err().to_string()
    }

    #[test]
    fn parses_the_spec_example() {
        let m = Manifest::parse(BASIC).unwrap();
        assert_eq!(m.project, "matyan");
        assert_eq!(m.prefix, "mt");
        assert_eq!(
            m.data,
            DataLocation::Branch {
                name: "matyan-data".into()
            }
        );
        assert!(m.extra.is_empty());
        assert_eq!(m.to_toml().unwrap(), BASIC);
    }

    #[test]
    fn data_locations() {
        let loc = |s: &str| DataLocation::parse(s).unwrap();
        assert_eq!(
            loc("repo:git@github.com:me/data.git#projects/web"),
            DataLocation::Repo {
                url: "git@github.com:me/data.git".into(),
                path: "projects/web".into()
            }
        );
        // The URL is everything before the last `#`.
        assert_eq!(
            loc("repo:https://h/x#frag.git#."),
            DataLocation::Repo {
                url: "https://h/x#frag.git".into(),
                path: ".".into()
            }
        );
        assert_eq!(
            loc("dir:../tracker"),
            DataLocation::Dir {
                path: "../tracker".into()
            }
        );
        for s in [
            "branch:matyan-data",
            "branch:team/tickets",
            "repo:/srv/data.git#a/b",
            "dir:.",
        ] {
            assert_eq!(loc(s).to_string(), s);
        }
    }

    #[test]
    fn bad_data_locations() {
        for s in [
            "matyan-data",
            "branch:",
            "branch:-x",
            "branch:a..b",
            "branch:a b",
            "branch:x.lock",
            "branch:.hidden",
            "branch:a/",
            "branch:HEAD",
            "repo:https://h/x",
            "repo:#a",
            "repo:https://h/x#",
            "repo:https://h/x#/abs",
            "repo:https://h/x#a/../b",
            "repo:https://h/x#a\\b",
            "repo:--upload-pack=evil#.",
            "repo:ext::sh -c touch% /tmp/pwned#.",
            "dir:",
            "dir:/abs",
            "dir:C:/x",
            "dir:a\\b",
        ] {
            let err = DataLocation::parse(s).unwrap_err();
            assert!(
                matches!(&err, Error::ManifestInvalid { key, .. } if key == "data"),
                "{s}: {err}"
            );
        }
    }

    #[test]
    fn bad_values_are_refused_with_the_key_named() {
        assert!(reason("project = \"x\"").contains("`matyan` is required"));
        assert!(reason(&BASIC.replace("\"matyan\"\n", "\"Matyan\"\n")).contains("`project`"));
        assert!(reason(&BASIC.replace("\"mt\"", "\"9mt\"")).contains("`prefix`"));
        assert!(reason(&BASIC.replace("prefix = \"mt\"\n", "")).contains("`prefix` is required"));
        assert!(reason(&BASIC.replace("\"mt\"", "7")).contains("must be a string"));
        assert!(reason(&BASIC.replace("matyan = 1", "matyan = \"1\"")).contains("integer"));
        assert!(reason(&BASIC.replace("matyan = 1", "matyan = 0")).contains("`matyan`"));
        assert!(reason("not toml =").contains("not valid TOML"));
    }

    #[test]
    fn a_newer_version_is_refused() {
        let err = Manifest::parse(&BASIC.replace("matyan = 1", "matyan = 2")).unwrap_err();
        assert!(matches!(err, Error::ManifestTooNew { version: 2, .. }));
        assert!(err.to_string().contains("upgrade Matyan"));
        assert_eq!(err.code(), "E_INVALID_DATA");
    }

    #[test]
    fn unknown_keys_survive_a_rewrite() {
        let text = format!(
            "{BASIC}owner = \"alice\"\nlimits = [1, 2]\n\n[future]\nmode = \"x\"\nnested = {{ a = 1 }}\n"
        );
        let m = Manifest::parse(&text).unwrap();
        assert_eq!(m.extra.len(), 3);
        let written = m.to_toml().unwrap();
        assert!(written.starts_with(BASIC), "{written}");
        let again = Manifest::parse(&written).unwrap();
        assert_eq!(again, m);
    }

    #[test]
    fn write_and_load_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(MANIFEST_FILE_NAME);
        let m = Manifest::new(
            "web",
            "wb",
            DataLocation::Repo {
                url: "https://example.com/data.git".into(),
                path: "web".into(),
            },
        )
        .unwrap();
        m.write(&path).unwrap();
        assert_eq!(Manifest::load(&path).unwrap(), m);
        assert!(Manifest::new("web", "WB", m.data.clone()).is_err());
    }

    #[test]
    fn load_errors_name_the_real_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(MANIFEST_FILE_NAME);
        fs::write(&path, BASIC.replace("\"mt\"", "\"MT\"")).unwrap();
        let err = Manifest::load(&path).unwrap_err();
        assert!(matches!(&err, Error::ManifestInvalid { path: p, .. } if p == &path));
    }

    fn write_manifest(dir: &Path, project: &str) {
        fs::write(
            dir.join(MANIFEST_FILE_NAME),
            BASIC.replace("\"matyan\"\n", &format!("\"{project}\"\n")),
        )
        .unwrap();
    }

    #[test]
    fn discovery_walks_up_and_the_nearest_wins() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a");
        let deep = a.join("b/c/d");
        fs::create_dir_all(&deep).unwrap();
        write_manifest(&a, "outer");

        let found = discover(&deep, None).unwrap();
        assert_eq!(found.manifest.project, "outer");
        assert_eq!(found.dir(), fsutil::canonicalize(&a).unwrap());

        write_manifest(&a.join("b"), "inner");
        assert_eq!(discover(&deep, None).unwrap().manifest.project, "inner");
        assert_eq!(discover(&a, None).unwrap().manifest.project, "outer");
    }

    #[test]
    fn a_directory_named_like_the_manifest_does_not_count() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a");
        fs::create_dir_all(a.join(MANIFEST_FILE_NAME)).unwrap();
        write_manifest(root.path(), "outer");
        assert_eq!(discover(&a, None).unwrap().manifest.project, "outer");
    }

    #[test]
    fn the_override_skips_the_walk() {
        let root = tempfile::tempdir().unwrap();
        let other = root.path().join("elsewhere");
        let here = root.path().join("here");
        fs::create_dir_all(&other).unwrap();
        fs::create_dir_all(&here).unwrap();
        write_manifest(&other, "other");
        write_manifest(&here, "here");

        let p = other.join(MANIFEST_FILE_NAME);
        assert_eq!(discover(&here, Some(&p)).unwrap().manifest.project, "other");
        // Relative overrides are relative to the start directory.
        let rel = Path::new("../elsewhere").join(MANIFEST_FILE_NAME);
        assert_eq!(
            discover(&here, Some(&rel)).unwrap().manifest.project,
            "other"
        );
        let missing = discover(&here, Some(&other.join("nope.toml"))).unwrap_err();
        assert!(matches!(missing, Error::ManifestOverrideMissing { .. }));
        assert_eq!(missing.code(), "E_NO_PROJECT");
    }

    #[test]
    fn no_manifest_is_e_no_project() {
        let root = tempfile::tempdir().unwrap();
        // Skip if some ancestor of the temp dir happens to hold a manifest.
        if root
            .path()
            .ancestors()
            .any(|d| d.join(MANIFEST_FILE_NAME).is_file())
        {
            return;
        }
        let err = discover(root.path(), None).unwrap_err();
        assert!(matches!(err, Error::ManifestNotFound { .. }));
        assert_eq!(err.code(), "E_NO_PROJECT");
        assert!(err.to_string().contains("matyan init"));
    }
}
