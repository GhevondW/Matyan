//! The one error type of this crate.
//!
//! Messages reach agents and humans directly, so each one says what happened, where, and what to
//! do next. [`Error::code`] maps each error to the stable `E_*` code of mcp.md section 6 and
//! cli.md section 4.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use matyan_core::ValidationError;

use crate::changes::InvalidFile;
use crate::lock::LockOwner;
use crate::manifest::{MANIFEST_FILE_NAME, MANIFEST_VERSION};

/// A `Result` with this crate's [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Everything that can go wrong in `matyan-store`.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A file-system operation failed.
    #[error("cannot {action} {}: {source}", path.display())]
    Io {
        /// What was being done, as a verb phrase: "read", "create the directory", ...
        action: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    /// Walk-up discovery found no manifest (runtime.md section 3).
    #[error(
        "no {MANIFEST_FILE_NAME} found in {} or any parent directory; run `matyan init` to \
         create a project, or set MATYAN_MANIFEST to the manifest's path",
        start.display()
    )]
    ManifestNotFound { start: PathBuf },

    /// `MATYAN_MANIFEST` (or another explicit path) names no regular file.
    #[error("MATYAN_MANIFEST names {}, which is not a file", path.display())]
    ManifestOverrideMissing { path: PathBuf },

    /// The manifest is not valid TOML.
    #[error("{}: not valid TOML: {message}", path.display())]
    ManifestSyntax { path: PathBuf, message: String },

    /// A manifest key is missing or breaks a rule of format.md section 2.
    #[error("{}: `{key}` {message}", path.display())]
    ManifestInvalid {
        path: PathBuf,
        key: String,
        message: String,
    },

    /// The manifest's `matyan` version is newer than this build supports.
    #[error(
        "{}: manifest version {version} is newer than this Matyan supports (version \
         {MANIFEST_VERSION}); upgrade Matyan",
        path.display()
    )]
    ManifestTooNew { path: PathBuf, version: i64 },

    /// A `branch:` manifest was resolved without a git common dir.
    #[error(
        "{} keeps its data on the branch `{branch}`, which needs a git repository, but no git \
         repository was found for it; run `git init` in its directory, or change `data` to \
         `dir:<path>`",
        manifest.display()
    )]
    GitRepoRequired { manifest: PathBuf, branch: String },

    /// Neither `MATYAN_HOME` nor a home directory is known.
    #[error(
        "cannot find the home directory; set MATYAN_HOME to the directory Matyan should use for \
         its global state"
    )]
    HomeUnknown,

    /// A global file (`config.toml`, `trusted.toml`, `replica.json`) is malformed.
    #[error("{}: {message}", path.display())]
    Config { path: PathBuf, message: String },

    /// An environment variable has a value this crate cannot use.
    #[error("{name} {message}")]
    EnvVar { name: &'static str, message: String },

    /// The OS random number generator failed.
    #[error("cannot get random bytes from the operating system: {0}")]
    Random(String),

    /// A lock was not free within its timeout (`E_LOCKED`). Nothing was changed.
    #[error("{}", lock_timeout_message(.path, .project, .waited, .owner))]
    LockTimeout {
        /// The lock file.
        path: PathBuf,
        /// The project, for the message, if the caller named it.
        project: Option<String>,
        /// How long this process waited.
        waited: Duration,
        /// The holder, as recorded in `<lock>.owner`, if the record could be read.
        owner: Option<Box<LockOwner>>,
    },

    /// A change was refused before writing because it does not validate.
    #[error("refusing to write the invalid change {rel_path}: {source}")]
    InvalidChange {
        rel_path: String,
        #[source]
        source: ValidationError,
    },

    /// A change file already exists with other bytes. Change files are content-addressed, so this
    /// only happens when something modified the file on disk.
    #[error(
        "{} already exists with different bytes; change files are never modified, so something \
         changed the file on disk; run `matyan doctor`",
        path.display()
    )]
    ChangeCollision { path: PathBuf },

    /// The project holds invalid change files and must not be opened (format.md section 10).
    #[error("{}", invalid_changes_message(.files))]
    InvalidChanges { files: Vec<InvalidFile> },

    /// A relative path from data (a git tree, for example) could name a file outside its base
    /// directory, so it was refused ([`crate::fsutil::join_rel_checked`]). Nothing was written.
    #[error("refusing the unsafe relative path {rel_path:?}: {reason}")]
    UnsafePath {
        rel_path: String,
        reason: &'static str,
    },
}

impl Error {
    /// The stable error code (mcp.md section 6) a client reports for this error.
    pub fn code(&self) -> &'static str {
        match self {
            Error::ManifestNotFound { .. } | Error::ManifestOverrideMissing { .. } => {
                "E_NO_PROJECT"
            }
            Error::LockTimeout { .. } => "E_LOCKED",
            Error::InvalidChanges { .. }
            | Error::ChangeCollision { .. }
            | Error::UnsafePath { .. }
            | Error::ManifestSyntax { .. }
            | Error::ManifestInvalid { .. }
            | Error::ManifestTooNew { .. } => "E_INVALID_DATA",
            Error::GitRepoRequired { .. }
            | Error::HomeUnknown
            | Error::Config { .. }
            | Error::EnvVar { .. } => "E_ARG",
            Error::Io { .. } | Error::Random(_) | Error::InvalidChange { .. } => "E_INTERNAL",
        }
    }
}

/// Builds an [`Error::Io`]; use as `.map_err(io_err("read", path))`.
pub(crate) fn io_err(action: &'static str, path: &Path) -> impl FnOnce(io::Error) -> Error {
    let path = path.to_path_buf();
    move |source| Error::Io {
        action,
        path,
        source,
    }
}

/// "3 s" for a second or more, "50 ms" below.
pub(crate) fn human_duration(d: &Duration) -> String {
    if d.as_secs() >= 1 {
        format!("{} s", d.as_secs())
    } else {
        format!("{} ms", d.as_millis())
    }
}

/// The `E_LOCKED` message of runtime.md section 8.
fn lock_timeout_message(
    path: &Path,
    project: &Option<String>,
    waited: &Duration,
    owner: &Option<Box<LockOwner>>,
) -> String {
    let name = lock_name(path);
    let which = match project {
        Some(p) => format!("the {name} lock of project {p}"),
        None => format!("the {name} lock {}", path.display()),
    };
    let by = match owner {
        Some(o) => format!("by {}", o.describe()),
        None => "by another process (it left no owner record)".to_string(),
    };
    format!(
        "{which} was held for {} {by}; nothing was changed. Retry; if it persists, check that \
         process.",
        human_duration(waited)
    )
}

/// `write` for `.../write.lock`.
pub(crate) fn lock_name(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "project".to_string())
}

/// The `E_INVALID_DATA` message: the count and the first few files.
fn invalid_changes_message(files: &[InvalidFile]) -> String {
    const SHOWN: usize = 5;
    let mut msg = format!(
        "{} invalid change file{} under ops/; the project is not opened until they are fixed \
         (run `matyan doctor`)",
        files.len(),
        if files.len() == 1 { "" } else { "s" }
    );
    for f in files.iter().take(SHOWN) {
        msg.push_str(&format!("\n  {f}"));
    }
    if files.len() > SHOWN {
        msg.push_str(&format!("\n  ... and {} more", files.len() - SHOWN));
    }
    msg
}
