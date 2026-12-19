//! The index's error type.

use matyan_core::ChangeId;
use rusqlite::ErrorCode;

/// Everything that can go wrong in the index.
#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    /// Any other SQLite error.
    #[error("SQLite error: {0}")]
    Sqlite(rusqlite::Error),

    /// The file is not a SQLite database, or SQLite found it corrupt. Recovery (runtime.md
    /// section 7): delete it with [`crate::Index::remove_files`], open again and rebuild.
    #[error("the index file is not a database or is corrupt: {0}")]
    Corrupt(String),

    /// The index was built by a newer Matyan. The process must not touch it, or two versions
    /// would keep rebuilding over each other (runtime.md section 7).
    #[error(
        "index built by a newer Matyan (schema {found_schema}, fold {found_fold}; this build \
         has schema {schema}, fold {fold}); upgrade or restart this process"
    )]
    NewerIndex {
        found_schema: i64,
        found_fold: i64,
        schema: i64,
        fold: i64,
    },

    /// The index belongs to another project or data location (runtime.md section 3, step 5).
    #[error(
        "the index belongs to project {found_project:?} at {found_location:?}, not to \
         project {project:?} at {location:?}; `matyan doctor --rebuild` re-binds it after a \
         deliberate rename"
    )]
    BindingMismatch {
        found_project: String,
        found_location: String,
        project: String,
        location: String,
    },

    /// The index is empty or has an older schema: call [`crate::Index::ensure_ready`] (under the
    /// write lock) and ingest every change file.
    #[error("the index is not built yet or has an older schema; rebuild it")]
    NotReady,

    /// A stored value could not be decoded. The index is a cache: rebuild it.
    #[error("bad data in the index: {0}")]
    BadData(String),

    /// A [`matyan_core::ChangeRecord`] whose raw JSON does not hash to its ID.
    #[error("change {0}: the record's raw JSON does not hash to its ID")]
    RecordMismatch(ChangeId),

    /// A write was attempted inside [`crate::Index::read`].
    #[error("a write was attempted inside a read snapshot")]
    WriteInRead,

    /// The SQLite build has no FTS5. The bundled build always has it.
    #[error("this SQLite build has no FTS5")]
    NoFts5,
}

impl IndexError {
    /// True if the error means the database file itself is unusable.
    pub fn is_corrupt(&self) -> bool {
        matches!(self, IndexError::Corrupt(_))
    }
}

impl From<rusqlite::Error> for IndexError {
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error_code() {
            Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt) => {
                IndexError::Corrupt(e.to_string())
            }
            _ => IndexError::Sqlite(e),
        }
    }
}

impl From<serde_json::Error> for IndexError {
    fn from(e: serde_json::Error) -> Self {
        IndexError::BadData(e.to_string())
    }
}

/// The index's result type.
pub type Result<T, E = IndexError> = std::result::Result<T, E>;

/// A shorthand for a [`IndexError::BadData`].
pub(crate) fn bad(detail: impl std::fmt::Display) -> IndexError {
    IndexError::BadData(detail.to_string())
}
