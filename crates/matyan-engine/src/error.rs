//! The engine's error type, with the stable codes of mcp.md section 6 and cli.md section 4.
//!
//! Every error carries an [`ErrorCode`], a message written for the agent or human who reads it,
//! and an optional hint. Some codes carry more: `E_STALE` the ticket as it is now
//! ([`Error::current`]), `E_INVALID_DATA` the bad files ([`Error::invalid_files`]),
//! `E_AMBIGUOUS` the matches ([`Error::matches`]).

use std::fmt;

use serde::Serialize;

use crate::dto::TicketFull;

/// The stable error codes shared by the CLI and the MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    Internal,
    Arg,
    NoProject,
    NotFound,
    Ambiguous,
    Deleted,
    Claimed,
    NotHolder,
    HumanOnly,
    UnknownStatus,
    Cycle,
    NoMatch,
    Choice,
    NotResolvable,
    Stale,
    Exists,
    Untrusted,
    InvalidData,
    Sync,
    RemoteInvalid,
    Locked,
    Aborted,
}

impl ErrorCode {
    /// The code as written in output: `E_STALE`.
    pub fn as_str(&self) -> &'static str {
        match self {
            ErrorCode::Internal => "E_INTERNAL",
            ErrorCode::Arg => "E_ARG",
            ErrorCode::NoProject => "E_NO_PROJECT",
            ErrorCode::NotFound => "E_NOT_FOUND",
            ErrorCode::Ambiguous => "E_AMBIGUOUS",
            ErrorCode::Deleted => "E_DELETED",
            ErrorCode::Claimed => "E_CLAIMED",
            ErrorCode::NotHolder => "E_NOT_HOLDER",
            ErrorCode::HumanOnly => "E_HUMAN_ONLY",
            ErrorCode::UnknownStatus => "E_UNKNOWN_STATUS",
            ErrorCode::Cycle => "E_CYCLE",
            ErrorCode::NoMatch => "E_NO_MATCH",
            ErrorCode::Choice => "E_CHOICE",
            ErrorCode::NotResolvable => "E_NOT_RESOLVABLE",
            ErrorCode::Stale => "E_STALE",
            ErrorCode::Exists => "E_EXISTS",
            ErrorCode::Untrusted => "E_UNTRUSTED",
            ErrorCode::InvalidData => "E_INVALID_DATA",
            ErrorCode::Sync => "E_SYNC",
            ErrorCode::RemoteInvalid => "E_REMOTE_INVALID",
            ErrorCode::Locked => "E_LOCKED",
            ErrorCode::Aborted => "E_ABORTED",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for ErrorCode {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

/// One invalid or missing change file that blocks the project (format.md section 10).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BadFile {
    /// Relative to the project directory, with `/`.
    pub path: String,
    /// A stable reason code: `missing`, `crlf_converted`, or a validation code such as
    /// `not_canonical`.
    pub reason: String,
    /// What is wrong, for people.
    pub detail: String,
}

/// An engine error.
#[derive(Debug, Clone)]
pub struct Error {
    pub code: ErrorCode,
    pub message: String,
    pub hint: Option<String>,
    /// `E_STALE`: the ticket as it is now.
    pub current: Option<Box<TicketFull>>,
    /// `E_INVALID_DATA`: every bad file.
    pub invalid_files: Vec<BadFile>,
    /// `E_AMBIGUOUS`: the IDs or paths that match.
    pub matches: Vec<String>,
    /// `E_SYNC` and `E_REMOTE_INVALID` from [`crate::Engine::sync`]: the sync report, with
    /// what was done before the failure.
    pub sync: Option<Box<crate::sync::SyncReport>>,
}

/// The engine's result type.
pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// An error with a code and a message.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Error {
            code,
            message: message.into(),
            hint: None,
            current: None,
            invalid_files: Vec::new(),
            matches: Vec::new(),
            sync: None,
        }
    }

    /// Adds a hint.
    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn arg(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Arg, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message).with_hint("search")
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message)
    }

    /// `E_INVALID_DATA` for these files.
    pub fn invalid_data(files: Vec<BadFile>) -> Self {
        const SHOWN: usize = 5;
        let mut message = format!(
            "{} invalid change file{} under ops/; the project is not opened until {} fixed",
            files.len(),
            if files.len() == 1 { "" } else { "s" },
            if files.len() == 1 {
                "it is"
            } else {
                "they are"
            },
        );
        for f in files.iter().take(SHOWN) {
            message.push_str(&format!("\n  {}: {}: {}", f.path, f.reason, f.detail));
        }
        if files.len() > SHOWN {
            message.push_str(&format!("\n  ... and {} more", files.len() - SHOWN));
        }
        Error {
            invalid_files: files,
            ..Error::new(ErrorCode::InvalidData, message)
        }
        .with_hint("ask the human to run `matyan doctor`")
    }

    /// The stable code as text.
    pub fn code_str(&self) -> &'static str {
        self.code.as_str()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl From<matyan_store::Error> for Error {
    fn from(e: matyan_store::Error) -> Self {
        let code = match e.code() {
            "E_NO_PROJECT" => ErrorCode::NoProject,
            "E_LOCKED" => ErrorCode::Locked,
            "E_INVALID_DATA" => ErrorCode::InvalidData,
            "E_ARG" => ErrorCode::Arg,
            _ => ErrorCode::Internal,
        };
        let mut err = Error::new(code, e.to_string());
        if let matyan_store::Error::InvalidChanges { files } = &e {
            err.invalid_files = files.iter().map(bad_file).collect();
        }
        match code {
            ErrorCode::NoProject => err.with_hint("the human runs `matyan init`"),
            ErrorCode::Locked => err.with_hint("retry"),
            ErrorCode::InvalidData => err.with_hint("ask the human to run `matyan doctor`"),
            _ => err,
        }
    }
}

impl From<matyan_index::IndexError> for Error {
    fn from(e: matyan_index::IndexError) -> Self {
        match &e {
            matyan_index::IndexError::BindingMismatch { .. } => {
                Error::new(ErrorCode::InvalidData, e.to_string())
                    .with_hint("run `matyan doctor --rebuild` after a deliberate rename")
            }
            _ => Error::internal(format!("index: {e}")),
        }
    }
}

impl From<matyan_git::GitError> for Error {
    fn from(e: matyan_git::GitError) -> Self {
        Error::internal(format!("git: {e}"))
    }
}

impl From<matyan_core::ValidationError> for Error {
    fn from(e: matyan_core::ValidationError) -> Self {
        Error::arg(format!("the change would be invalid: {e}"))
    }
}

/// A store [`matyan_store::InvalidFile`] as a [`BadFile`].
pub(crate) fn bad_file(f: &matyan_store::InvalidFile) -> BadFile {
    BadFile {
        path: f.rel_path.clone(),
        reason: f.code().to_string(),
        detail: f.detail.clone(),
    }
}

/// An IO error as an `E_INTERNAL` error naming the path.
pub(crate) fn io_error(action: &str, path: &std::path::Path, e: std::io::Error) -> Error {
    Error::internal(format!("cannot {action} {}: {e}", path.display()))
}
