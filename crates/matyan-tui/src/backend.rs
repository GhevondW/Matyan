//! The interface between the screens and the engine.
//!
//! The TUI is one more engine client (ui.md section 1): every write goes through the engine,
//! with the same checks as the CLI (validity, trust, statuses, human-only rules, cycles). The
//! backend enforces those rules; the UI only shows its errors. [`crate::fake::FakeBackend`]
//! implements this trait in memory for tests.

use std::collections::BTreeMap;
use std::fmt;

use serde_json::Value;

use crate::model::{Gate, KnownProject, Snapshot, SyncReport, TicketDetail};

/// An error from the backend: an error code as in mcp.md section 6 (`E_HUMAN_ONLY`,
/// `E_LOCKED`, `E_UNTRUSTED`, `E_CYCLE`, `E_CHOICE`, ...) and a message for the human.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{code}: {message}")]
pub struct UiError {
    pub code: String,
    pub message: String,
}

impl UiError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        UiError {
            code: code.into(),
            message: message.into(),
        }
    }

    /// Whether the project write lock timed out (runtime.md, `E_LOCKED`).
    pub fn is_locked(&self) -> bool {
        self.code == "E_LOCKED"
    }
}

/// The engine operations the TUI needs.
///
/// Reads are cheap (the index answers them). Writes are one change each and are current on this
/// machine at once. [`UiBackend::sync_job`] is the only operation that may take long; it is
/// handed to a background thread.
pub trait UiBackend {
    /// Whether the project can be opened: trusted and valid, untrusted, or invalid (R2).
    fn gate(&mut self) -> Result<Gate, UiError>;

    /// Trust the project on this machine (as `matyan trust`, cli.md section 6.2).
    fn trust(&mut self) -> Result<(), UiError>;

    /// The cheap local refresh of D3 (runtime.md section 6): ingest change files written by
    /// other processes on this machine and hand-edited views. Never fetches. Returns whether
    /// anything changed since the last call.
    fn refresh(&mut self) -> Result<bool, UiError>;

    /// The board, inbox and status-bar data, read at one moment.
    fn snapshot(&mut self) -> Result<Snapshot, UiError>;

    /// One ticket in full, with its unresolved conflicts (description texts included).
    fn ticket(&mut self, id: &str) -> Result<TicketDetail, UiError>;

    /// The tickets that match search words, as `matyan search` matches them.
    fn search(&mut self, words: &str) -> Result<Vec<String>, UiError>;

    /// Create a ticket. The report's `ticket` is the new ID.
    fn create(&mut self, ticket: NewTicket) -> Result<WriteReport, UiError>;

    /// Change a ticket: fields, sets, description, a comment, a forced release and conflict
    /// resolutions, all in **one change** (mcp.md sections 3.7 and 5.7).
    fn update(&mut self, update: TicketUpdate) -> Result<WriteReport, UiError>;

    /// Claim a ticket for this actor, with the project's default lease. `takeover` takes a claim
    /// held by someone else (cli.md section 6.8).
    fn claim(&mut self, id: &str, takeover: bool) -> Result<WriteReport, UiError>;

    /// Release this actor's claim.
    fn release(&mut self, id: &str) -> Result<WriteReport, UiError>;

    /// Answer an ask (an `answer` op). `ask` is the full op ID.
    fn answer(&mut self, ask: &str, text: &str) -> Result<WriteReport, UiError>;

    /// The ticket in the view format (format.md section 12), for `E`.
    fn view_text(&mut self, id: &str) -> Result<String, UiError>;

    /// Apply an edited view, as `matyan update --edit` does. `original` is the text that
    /// [`UiBackend::view_text`] returned when editing began.
    fn apply_view_text(
        &mut self,
        id: &str,
        original: &str,
        edited: &str,
    ) -> Result<WriteReport, UiError>;

    /// A sync to run on a background thread (runtime.md section 10). The job must not borrow
    /// the backend: it opens what it needs itself.
    fn sync_job(&mut self) -> Result<SyncJob, UiError>;

    /// The projects known on this machine (`P`).
    fn projects(&mut self) -> Result<Vec<KnownProject>, UiError>;

    /// Switch to another known project, by manifest path.
    fn switch_project(&mut self, manifest: &str) -> Result<(), UiError>;

    /// How many changes [`UiBackend::update`] writes for `update`: one, unless the backend has
    /// to split it (the save confirmation says so).
    fn changes_needed(&self, update: &TicketUpdate) -> usize {
        let _ = update;
        1
    }
}

/// A new ticket (the `n` form).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NewTicket {
    pub title: String,
    pub ticket_type: Option<String>,
    pub priority: Option<u8>,
    pub labels: Vec<String>,
    /// `None` means `default_status`.
    pub status: Option<String>,
    pub description: Option<String>,
}

/// One write to one ticket. Fields that are `None` or empty are not touched.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TicketUpdate {
    pub id: String,
    pub title: Option<String>,
    pub status: Option<String>,
    pub priority: Option<u8>,
    /// `Some(None)` clears the assignee.
    pub assignee: Option<Option<String>>,
    pub ticket_type: Option<String>,
    /// `true` deletes the ticket, `false` restores it.
    pub deleted: Option<bool>,
    /// `+<label>` or `-<label>`.
    pub labels: Vec<String>,
    /// `+<id>` or `-<id>`.
    pub deps: Vec<String>,
    /// `+<kind>:<target>` or `-<kind>:<target>`.
    pub links: Vec<String>,
    /// Extra fields, written as `set` ops; `null` clears one.
    pub fields: BTreeMap<String, Value>,
    /// A new description, with the base the human started from (format.md section 8.5).
    pub description: Option<DescriptionEdit>,
    /// A comment note, written in the same change (for example the reason of `R` return).
    pub comment: Option<String>,
    /// Force-release the current claim (`release` with `force`), for a `claim` conflict.
    pub release_force: bool,
    /// Conflicts on this ticket to resolve, each with its own choice.
    pub resolutions: Vec<Resolution>,
}

impl TicketUpdate {
    pub fn new(id: impl Into<String>) -> Self {
        TicketUpdate {
            id: id.into(),
            ..TicketUpdate::default()
        }
    }

    /// Whether the update writes nothing.
    pub fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.status.is_none()
            && self.priority.is_none()
            && self.assignee.is_none()
            && self.ticket_type.is_none()
            && self.deleted.is_none()
            && self.labels.is_empty()
            && self.deps.is_empty()
            && self.links.is_empty()
            && self.fields.is_empty()
            && self.description.is_none()
            && self.comment.is_none()
            && !self.release_force
            && self.resolutions.is_empty()
    }
}

/// A description written from the TUI's editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DescriptionEdit {
    /// The `head` shown when editing began (`None` if the ticket had no description).
    pub base: Option<String>,
    pub text: String,
}

/// The resolution of one conflict (mcp.md section 3.7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    pub conflict: String,
    pub choice: ResolveChoice,
}

/// What a resolution chooses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveChoice {
    /// Accept the state as it is now: only `resolve` with `keep`.
    Keep,
    /// Same effect as keep; records that it was not a real problem (claims: `m`).
    Dismiss,
    /// Take the candidate with this label (`a`, `b`, ...). The backend writes its value as
    /// mcp.md section 3.7 says, and records `ours` or `theirs` with `pick`.
    Pick(char),
    /// The same update sets the value (a field, the description, `deleted`): `resolve` with
    /// `edit`.
    Edit,
}

impl ResolveChoice {
    /// The word for the confirmation list, relative to this replica.
    pub fn word(&self) -> &'static str {
        match self {
            ResolveChoice::Keep => "keep",
            ResolveChoice::Dismiss => "dismiss",
            ResolveChoice::Pick(_) => "pick",
            ResolveChoice::Edit => "edit",
        }
    }
}

/// What a write did, for the toast line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WriteReport {
    /// The change written, if anything was written.
    pub change: Option<String>,
    /// The ticket written (the new ID for a create).
    pub ticket: Option<String>,
    /// Lines that describe what was written, as the CLI prints them.
    pub lines: Vec<String>,
    /// Resolutions skipped because someone else resolved the conflict first
    /// (`cf-... already resolved by <actor>`).
    pub skipped: Vec<String>,
}

/// The progress callback of a sync job: it receives the step, `commit`, `fetch`, `merge`,
/// `push` or `push (try 2/5)`.
pub type SyncProgress<'a> = &'a (dyn Fn(&str) + Sync);

/// A sync to run on a background thread.
pub struct SyncJob {
    #[allow(clippy::type_complexity)]
    run: Box<dyn FnOnce(SyncProgress<'_>) -> Result<SyncReport, UiError> + Send>,
}

impl SyncJob {
    pub fn new<F>(run: F) -> Self
    where
        F: FnOnce(SyncProgress<'_>) -> Result<SyncReport, UiError> + Send + 'static,
    {
        SyncJob { run: Box::new(run) }
    }

    /// Run the sync, reporting each step to `progress`.
    pub fn run(self, progress: SyncProgress<'_>) -> Result<SyncReport, UiError> {
        (self.run)(progress)
    }
}

impl fmt::Debug for SyncJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SyncJob")
    }
}
