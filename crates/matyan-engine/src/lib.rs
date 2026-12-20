//! The library API every Matyan client uses (CLI, MCP server, TUI): open or init a project,
//! refresh, write changes, query, generated views, notices, and `doctor`.
//!
//! Specs: `docs/spec/runtime.md` (process model, local state, discovery, write and read paths,
//! locks, first connection, trust, views, failure modes), `docs/spec/format.md`, and the shared
//! rules of `docs/spec/mcp.md` section 3, which the CLI twins follow too.
//!
//! # Lifecycle
//!
//! ```no_run
//! use matyan_engine::{Engine, OpenOptions, CreateRequest, ListFilter};
//!
//! let mut engine = Engine::open(OpenOptions::from_process("."))?; // discovery, index, refresh
//! let created = engine.create(&CreateRequest { title: "Fix the bug".into(), ..Default::default() })?;
//! let tickets = engine.list(&ListFilter::default())?;
//! # Ok::<(), matyan_engine::Error>(())
//! ```
//!
//! An [`Engine`] is one open project. It is `Send` but not `Sync`: a long-lived client keeps one
//! per thread. Every public operation runs the per-operation flow of runtime.md section 1:
//! ingest hand-edited views, refresh (pick up other processes' files; fail closed with
//! `E_INVALID_DATA`), run, regenerate views if the index moved.
//!
//! # API map
//!
//! | Area | Calls |
//! |---|---|
//! | Open | [`Engine::open`], [`Engine::init`], [`OpenOptions`], [`InitOptions`], [`Engine::refresh`], [`Engine::version`] |
//! | Identity | [`actor::cli_actor`], [`actor::mcp_actor`], [`actor::human_actor`], [`Engine::set_actor`] |
//! | Trust | [`Engine::is_trusted`], [`Engine::trust`], [`Engine::revoke_trust`], [`Engine::project_context`] |
//! | Writes | [`Engine::create`], [`Engine::update`], [`Engine::comment`], [`Engine::handoff`], [`Engine::claim`], [`Engine::release`], [`Engine::next_claim`], [`Engine::ask_human`], [`Engine::answer`], [`Engine::config_set`], [`Engine::resolve_conflicts`] |
//! | Reads | [`Engine::get`], [`Engine::ticket`], [`Engine::list`], [`Engine::search`], [`Engine::next`], [`Engine::inbox`], [`Engine::conflicts`], [`Engine::status_counts`], [`Engine::config_get`], [`Engine::config_list`], [`Engine::resume`], [`Engine::resolve`] |
//! | Views | [`Engine::views_dir`], [`Engine::regenerate_all_views`], [`Engine::take_view_reports`] |
//! | Notices | [`SessionState`], [`Engine::collect_notices`], [`Engine::state_notices`], [`Engine::take_warnings`], [`arrange_notices`] (order, at most 10, the rest held), [`compact::Shown`] |
//! | Editor | [`Engine::edit_buffer`], [`Engine::apply_edit_buffer`] (`matyan update -e`) |
//! | Sync | [`Engine::sync`], [`Engine::sync_with_progress`] ([`SyncOptions`] → [`SyncReport`], also on `E_SYNC` / `E_REMOTE_INVALID` errors as [`Error::sync`]), [`Engine::status`] ([`StatusReport`]), [`Engine::sync_state`] ([`SyncState`], cheap, for the `sync_stale` and `sync_refused` notices); `sync_before_claim` runs inside [`Engine::claim`] and [`Engine::next_claim`] ([`ClaimSync`]) |
//! | Repair | [`Engine::doctor`] |
//! | Code and import | [`Engine::link_scan`] (`Ticket:` trailers, cli.md 6.23), [`Engine::import_tasks`] (`tasks/*.md`, cli.md 6.24) |
//! | Machine | [`machine::trust_entries`], [`machine::manifest_for_project`], [`Engine::trust_info`], [`machine::machine_config_get`] / `_set` / `_list` |
//! | Text | [`compact`]: the line formats of mcp.md section 4 (T-, META-, C-, Q-lines, G-blocks, tool bodies, notice lines), shared by the MCP server and the CLI's `--compact` |
//!
//! Results are the typed structs of [`dto`] and of each operation (they serialize to the JSON
//! of cli.md section 5); clients format them. Errors carry the stable codes of mcp.md section
//! 6 ([`ErrorCode`]).
//!
//! "Claimed right now" follows [`matyan_index::LeaseRule::LocalBounded`]: a lease ends at the
//! earlier of the fold's expiry and the time this replica first stored the claim plus the lease
//! (format.md 8.6). Ready work, cycles, the inbox and categories come from
//! `matyan_core::query`, over states whose lease ends are clamped to that rule.

pub mod actor;
pub mod clock;
pub mod compact;
pub mod derived;
pub mod diff;
pub mod doctor;
pub mod dto;
pub mod error;
pub mod fold;
mod gitmode;
pub mod ids;
pub mod import;
pub mod links;
pub mod machine;
pub mod notices;
pub mod open;
pub mod ops;
pub mod read;
pub mod refresh;
pub mod settings;
pub mod sync;
mod sync_claim;
mod sync_doctor;
pub mod sync_status;
pub mod viewedit;
pub mod views;
mod write;

pub use actor::ActorEnv;
pub use clock::{Clock, SharedClock, SystemClock, TestClock};
pub use doctor::{Check, DoctorOptions, DoctorReport, Level};
pub use dto::{
    AnswerDto, AskDto, CandidateDto, ClaimDto, ConflictDetail, ConflictDto, HunkDto, NoteDto,
    ResolvedByDto, ResolvedDto, StampDto, Ticket, TicketFull, WriteDto,
};
pub use error::{BadFile, Error, ErrorCode, Result};
pub use ids::Target;
pub use import::{ImportRequest, ImportResult, TaskFile, parse_task};
pub use links::{LinkScanRequest, LinkScanResult};
pub use notices::{
    HeldNotice, NOTICE_ORDER, Notice, SessionState, StateNotice, arrange_notices, notice_rank,
};
pub use open::{Engine, InitOptions, InitReport, LockWaitFn, OpenOptions, Warning};
pub use ops::{
    AnswerRequest, AnswerResult, AskRequest, AskResult, Choice, ClaimKind, ClaimRequest,
    ClaimResult, CreateRequest, CreateResult, DescriptionEdit, Guards, HandoffRequest,
    HandoffResult, NextClaimRequest, NextClaimResult, ReleaseRequest, ReleaseResult, Resolve,
    SetEdit, StatusChange, TextEdit, UpdateRequest, UpdateResult, format_dur,
};
pub use read::{
    ConfigValue, ConflictFilter, GetResult, HeldFilter, HeldTicket, Hidden, InboxCounts,
    InboxResult, ListFilter, ListResult, NextQuery, NextResult, ResumeQuery, ResumeResult,
    SearchQuery, SearchResult, SortKey,
};
pub use refresh::RefreshReport;
pub use settings::{Category, ProjectSettings};
pub use sync::{
    ClaimLost, CrashPoint, FetchError, LastFetch, RefusedFetch, RejectedPath, SyncOptions,
    SyncReport, SyncStatus, SyncWarning,
};
pub use sync_claim::ClaimSync;
pub use sync_status::{StatusReport, SyncState};
pub use viewedit::{EditBuffer, ViewReport, ViewReportKind};
pub use views::ViewsReport;

#[cfg(test)]
mod tests {
    /// Long-lived clients (the MCP server, the TUI) move an engine to a worker thread.
    #[test]
    fn the_engine_is_send() {
        fn send<T: Send>() {}
        send::<crate::Engine>();
        send::<crate::Error>();
        send::<crate::SessionState>();
    }
}
