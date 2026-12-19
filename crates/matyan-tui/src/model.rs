//! The plain data the screens show. A [`crate::UiBackend`] fills these from the engine; the UI
//! never reads the index or the change files itself.
//!
//! IDs are plain strings here (ticket IDs, op IDs, conflict IDs) because the UI only displays
//! and compares them. Times are HLCs or milliseconds since the Unix epoch (UTC).

use std::collections::BTreeMap;

use matyan_core::Hlc;
use matyan_core::query::{Category, Settings};
use serde_json::Value;

/// Whether the project can be opened (ui.md section 10).
#[derive(Debug, Clone, PartialEq)]
pub enum Gate {
    /// Trusted (or opened read-only already) and valid: show the board.
    Open,
    /// Not trusted on this machine: the trust screen.
    Untrusted(TrustInfo),
    /// Some file under `ops/` is invalid (R2): only the invalid-data screen.
    Invalid(InvalidData),
}

/// What the trust screen shows (ui.md section 10).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrustInfo {
    pub project: String,
    pub prefix: String,
    /// The manifest's path, as text.
    pub manifest: String,
    /// The manifest's `data` value, for example `branch:matyan-data`.
    pub data: String,
    pub remote: Option<String>,
    pub tickets: usize,
    /// The project's `context` setting (the text given to agents).
    pub context: Option<String>,
}

/// The invalid files that keep the project closed (ui.md section 10).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InvalidData {
    pub files: Vec<InvalidFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidFile {
    /// Relative to the project directory, for example `ops/2026-12/...json`.
    pub path: String,
    /// Why it is invalid, in words.
    pub reason: String,
}

/// Everything the board, the inbox, the title bar and the status bar need, read at one moment.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Snapshot {
    pub project: ProjectInfo,
    /// The actor ID this process writes as (cli.md section 2).
    pub me: String,
    pub settings: Settings,
    /// Every existing ticket, deleted ones included (with `deleted`), in the order of ready work:
    /// priority (none after 4), then the first `create` (format.md section 8.9).
    pub tickets: Vec<TicketSummary>,
    pub inbox: InboxData,
    pub status: StatusInfo,
}

impl Snapshot {
    pub fn ticket(&self, id: &str) -> Option<&TicketSummary> {
        self.tickets.iter().find(|t| t.id == id)
    }
}

/// The project shown in the title bar.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectInfo {
    pub project: String,
    pub prefix: String,
}

/// One ticket as the board shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct TicketSummary {
    pub id: String,
    pub title: String,
    /// The effective status (`default_status` if never set).
    pub status: String,
    pub category: Category,
    pub priority: Option<u8>,
    pub ticket_type: Option<String>,
    pub assignee: Option<String>,
    pub labels: Vec<String>,
    /// The holder's actor ID if the ticket is claimed right now (format.md section 8.6).
    pub holder: Option<String>,
    /// Unresolved conflicts of every kind, `claim` and `cycle` included.
    pub conflicts: usize,
    /// Unanswered asks that name this ticket.
    pub asks: usize,
    /// Some dependency is not satisfied (format.md section 8.9).
    pub waiting: bool,
    pub deleted: bool,
    /// The HLC of the last change that touched the ticket (`updated`, the revision).
    pub updated: Option<Hlc>,
    /// The actor of that change.
    pub updated_by: Option<String>,
    /// The actor who wrote the current `status` value, if it was ever set.
    pub status_by: Option<String>,
}

impl Default for TicketSummary {
    fn default() -> Self {
        TicketSummary {
            id: String::new(),
            title: String::new(),
            status: "todo".into(),
            category: Category::Todo,
            priority: None,
            ticket_type: None,
            assignee: None,
            labels: Vec::new(),
            holder: None,
            conflicts: 0,
            asks: 0,
            waiting: false,
            deleted: false,
            updated: None,
            updated_by: None,
            status_by: None,
        }
    }
}

/// The inbox (format.md section 8.9, ui.md section 7).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct InboxData {
    /// Unanswered asks, oldest first.
    pub asks: Vec<AskInfo>,
    /// Unresolved conflicts except kind `claim`, of tickets that exist, cycles included. The UI
    /// groups them by ticket. Description texts (`ConflictInfo::desc`) may be left out here.
    pub conflicts: Vec<ConflictInfo>,
    /// Tickets in category `review` that are not deleted, by priority.
    pub review: Vec<String>,
}

/// The status bar's data (ui.md section 2.1).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StatusInfo {
    /// Change files not yet committed.
    pub pending: u64,
    /// Commits not pushed and not merged, as of the last fetch; `None` before the first fetch.
    pub ahead: Option<u64>,
    pub behind: Option<u64>,
    /// The last successful fetch by any process on this machine (ms since the epoch).
    pub last_fetch_ms: Option<u64>,
    pub mode: DataMode,
    /// The remote's name, if one is configured.
    pub remote: Option<String>,
    pub trusted: bool,
    /// The last fetch brought this many invalid files and nothing was merged (R2).
    pub remote_invalid: Option<usize>,
    /// Some changes are dated more than 10 minutes ahead of this clock.
    pub clock_skew: bool,
    /// The actor is an agent (cli.md section 2): human-only statuses are refused.
    pub agent_mode: bool,
}

/// Where the data lives (format.md section 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DataMode {
    #[default]
    Branch,
    Repo,
    Dir,
}

/// One ticket in full, for the detail screen and the conflict review.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TicketDetail {
    pub summary: TicketSummary,
    /// Every last-writer-wins field that was ever set (`title`, `status`, `priority`,
    /// `assignee`, `type`, `deleted` and extra fields), with who wrote it.
    pub fields: BTreeMap<String, FieldInfo>,
    /// The claim right now, if any.
    pub claim: Option<ClaimInfo>,
    pub deps: Vec<DepInfo>,
    pub links: Vec<String>,
    /// Extra set fields (format.md section 7), by name.
    pub extra_sets: BTreeMap<String, Vec<String>>,
    pub description: String,
    /// The change that produced the current description (the base of the next edit).
    pub description_head: Option<String>,
    /// Notes in total order, synthetic `revision` notes included.
    pub notes: Vec<NoteInfo>,
    /// Asks that name this ticket, answered or not, oldest first.
    pub asks: Vec<AskInfo>,
    /// Unresolved conflicts of every kind on this ticket, `claim` and `cycle` included, with
    /// description texts filled in.
    pub conflicts: Vec<ConflictInfo>,
}

impl TicketDetail {
    pub fn field(&self, name: &str) -> Option<&Value> {
        self.fields.get(name).map(|f| &f.value)
    }
}

/// A last-writer-wins value and who wrote it.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldInfo {
    pub value: Value,
    pub actor: String,
    pub hlc: Hlc,
}

/// A valid claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimInfo {
    pub holder: String,
    /// When the lease ends (ms since the epoch), as format.md section 8.6 decides it locally.
    pub lease_ends_ms: u64,
}

/// A dependency and the status of the ticket it names (`None` if that ticket doesn't exist).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepInfo {
    pub id: String,
    pub status: Option<String>,
}

/// A note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteInfo {
    /// The op ID, or `rev:<change ID>` for a revision note.
    pub id: String,
    pub hlc: Hlc,
    pub actor: String,
    pub kind: String,
    pub body: String,
}

/// A question for the human and its answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskInfo {
    /// The full op ID, `<32 hex>/<n>`.
    pub id: String,
    pub hlc: Hlc,
    pub actor: String,
    pub question: String,
    pub options: Vec<String>,
    pub ticket: Option<String>,
    pub answer: Option<AnswerInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerInfo {
    pub text: String,
    pub actor: String,
    pub hlc: Hlc,
}

/// The kinds of conflict (format.md sections 8.7 and 8.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConflictKind {
    #[default]
    Field,
    Desc,
    Claim,
    Delete,
    Create,
    Cycle,
}

/// An unresolved conflict, ready to review.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ConflictInfo {
    /// `cf-` and 12 hex characters.
    pub id: String,
    pub kind: ConflictKind,
    /// The ticket it is on. For a cycle: the member it is listed under.
    pub ticket: String,
    /// For kind `field`.
    pub field: Option<String>,
    /// In total order; candidate `i` has the label `a + i`.
    pub candidates: Vec<CandidateInfo>,
    /// The candidate the fold kept (format.md 8.7 `result`), by index.
    pub result: Option<usize>,
    /// For kind `field`: the field's value now.
    pub now: Option<Value>,
    /// For kind `delete`: whether the ticket is deleted now.
    pub deleted_now: bool,
    /// For kind `desc`: the common base and the current text. May be `None` in the inbox.
    pub desc: Option<DescTexts>,
    /// For kind `cycle`: the dependency edges `(ticket, dep)` inside the loop, in loop order.
    pub cycle: Vec<(String, String)>,
}

/// The texts of a description conflict.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DescTexts {
    /// The common base the two versions started from (`""` if none).
    pub base: String,
    /// The description now.
    pub now: String,
}

/// One candidate of a conflict.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CandidateInfo {
    pub op: String,
    pub hlc: Hlc,
    pub actor: String,
    /// The machine of the replica that wrote it.
    pub machine: String,
    /// Written by this replica (mcp.md section 3.7).
    pub ours: bool,
    /// Kind `field`: the value written.
    pub value: Option<Value>,
    /// Kind `desc`: the text this candidate's version produced (`versions[...]`).
    pub text: Option<String>,
    /// Kind `delete`: this candidate is the delete (otherwise it is an edit).
    pub deletes: bool,
    /// A short description of what the candidate did, for kinds `delete`, `create` and `claim`
    /// (for example the fields an edit touched: `status, labels`).
    pub summary: String,
}

/// A project known on this machine (`P`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownProject {
    pub project: String,
    pub prefix: String,
    /// The manifest path, which identifies the entry.
    pub manifest: String,
    pub current: bool,
}

/// The result of a sync (runtime.md section 10, "Sync report").
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SyncReport {
    pub status: SyncStatus,
    pub committed: u64,
    pub received: u64,
    pub pushed: u64,
    pub received_tickets: Vec<String>,
    /// Conflict IDs first found during this sync.
    pub new_conflicts: Vec<String>,
    /// Local actors whose claims were overturned, as `"<ticket> <actor>"` or similar text.
    pub claims_lost: Vec<String>,
    /// Files the validity gate refused.
    pub rejected: Vec<InvalidFile>,
    pub warnings: Vec<String>,
    /// The error, for a failed sync.
    pub message: Option<String>,
    /// The last lines of git's error output, on failure.
    pub git_stderr: Vec<String>,
}

/// How a sync ended (runtime.md section 10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyncStatus {
    #[default]
    Ok,
    /// No remote: committed only.
    CommittedOnly,
    Offline,
    Auth,
    /// The validity gate refused the incoming data (R2).
    Rejected,
    PushFailed,
    PushRefused,
    Error,
    /// `dir:` data: sync is not available.
    NotAvailable,
}

impl SyncStatus {
    /// Whether the sync failed (a box with git's error output, `s` retries).
    pub fn is_failure(&self) -> bool {
        matches!(
            self,
            SyncStatus::Offline
                | SyncStatus::Auth
                | SyncStatus::PushFailed
                | SyncStatus::PushRefused
                | SyncStatus::Error
        )
    }
}
