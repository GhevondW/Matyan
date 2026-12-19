//! The operations behind the tools. The server parses and checks parameters, renders the
//! engine's typed results with `matyan_engine::compact` (the text the CLI's `--compact` prints
//! too), and assembles notices; a [`Backend`] runs the operations on a project and keeps the
//! session's state. [`crate::EngineBackend`] implements it on `matyan-engine`.

use std::collections::BTreeSet;

use matyan_engine::Error;
use matyan_engine::dto::ConflictDto;
use matyan_engine::ops::{
    AskResult, ClaimResult, CreateResult, HandoffResult, NextClaimResult, ReleaseResult,
    UpdateResult,
};
use matyan_engine::read::{GetResult, NextResult, ResumeResult, SearchResult};

use crate::params::*;

/// The project's state, for the state notices of mcp.md section 4.5.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectStatus {
    pub project: String,
    /// The directory of the manifest, for the `untrusted` notice.
    pub manifest_dir: String,
    pub trusted: bool,
    /// The last sync on this replica refused this many invalid incoming files.
    pub sync_refused: Option<usize>,
    pub sync_stale: Option<SyncStale>,
}

/// A sync that is overdue (`sync_stale`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncStale {
    /// `None`: there never was a fetch.
    pub last_fetch_age_s: Option<u64>,
    pub unpushed: usize,
}

/// One notice line, `! <kind>...`, with its kind (for the order of mcp.md section 4.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeLine {
    pub kind: String,
    pub line: String,
}

/// What a response body showed: the conflicts (unresolved, as C-lines) and the answered asks
/// (as Q-lines). They count as delivered notices (mcp.md section 4.5).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shown {
    pub conflicts: BTreeSet<String>,
    /// Ask op IDs.
    pub answered: BTreeSet<String>,
}

/// `next`, with or without `claim`.
#[derive(Debug, Clone, PartialEq)]
pub enum NextReply {
    List(NextResult),
    Claimed(Box<NextClaimResult>),
}

/// What `sync` did (mcp.md section 5.12).
#[derive(Debug, Clone, PartialEq)]
pub enum SyncReport {
    /// The project's data lives in a `dir:` location: there is nothing to sync.
    DirData,
    NoRemote {
        committed: usize,
    },
    Synced {
        committed: usize,
        pushed: bool,
        received: usize,
        received_tickets: usize,
        /// All new conflicts in the project.
        new_conflicts: Vec<ConflictDto>,
    },
}

/// The project context for the `matyan://context` resource (mcp.md section 7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextResource {
    Available(String),
    /// Listed only when the project is trusted.
    Untrusted,
    /// The project has no context.
    None,
}

/// One method per tool operation, plus the session's notices and the resource.
///
/// The server calls the methods one at a time, in arrival order. Errors are engine errors with
/// the stable codes of mcp.md section 6; the server answers them as `isError` results.
pub trait Backend: Send + 'static {
    /// Fixes this session's actor once the client is known (`clientInfo.name`); later calls do
    /// nothing. Called before every tool call.
    fn start(&mut self, client_name: Option<&str>);

    /// This session's actor ID (`me`), or `None` while no project is open.
    fn actor_id(&self) -> Option<String>;

    /// Now, on the backend's clock, in milliseconds.
    fn now_ms(&self) -> u64;

    /// Opens the project if needed and reports its state. `E_NO_PROJECT` and `E_INVALID_DATA`
    /// fail every tool (mcp.md sections 1 and 3.1).
    fn status(&mut self) -> Result<ProjectStatus, Error>;

    fn next(&mut self, p: &NextParams) -> Result<NextReply, Error>;
    fn get(&mut self, p: &GetParams) -> Result<GetResult, Error>;
    fn search(&mut self, p: &SearchParams) -> Result<SearchResult, Error>;
    fn claim(&mut self, p: &ClaimParams) -> Result<ClaimResult, Error>;
    fn release(&mut self, p: &ReleaseParams) -> Result<ReleaseResult, Error>;
    fn create(&mut self, p: &CreateParams) -> Result<CreateResult, Error>;
    fn update(&mut self, p: &UpdateParams) -> Result<UpdateResult, Error>;
    fn comment(&mut self, p: &CommentParams) -> Result<UpdateResult, Error>;
    fn handoff(&mut self, p: &HandoffParams) -> Result<HandoffResult, Error>;
    fn resume(&mut self, p: &ResumeParams) -> Result<ResumeResult, Error>;
    fn ask_human(&mut self, p: &AskParams) -> Result<AskResult, Error>;
    fn sync(&mut self, p: &SyncParams) -> Result<SyncReport, Error>;

    /// The event notices and warnings for this session since the last call, given what this
    /// call's response body `shown` (which counts as delivered). Called after every tool call.
    fn notices(&mut self, shown: &Shown) -> Vec<NoticeLine>;

    /// The project context (mcp.md section 7).
    fn context(&mut self) -> Result<ContextResource, Error>;
}
