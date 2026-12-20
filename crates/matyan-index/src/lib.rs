//! The disposable SQLite index of one project: it stores every ingested change and the folded
//! state of every ticket and of the project, and answers the queries of the CLI, MCP server and
//! TUI. It is a cache: it can always be rebuilt from the change files, and it is never
//! committed.
//!
//! Specs: `docs/spec/runtime.md` sections 6 (refresh) and 7 (the index), `docs/spec/format.md`
//! sections 6 (order and `seen`), 8 (the fold) and 9 (settings), ADR-0016.
//!
//! # What the index does and does not do
//!
//! The index stores and queries. It never lists directories, reads change files, takes the
//! project write lock or runs the fold: the engine does those and hands the index validated
//! [`ChangeRecord`](matyan_core::ChangeRecord)s and folded
//! [`TicketState`](matyan_core::TicketState)s / [`ProjectState`](matyan_core::ProjectState)s.
//! Functions that refold ([`Index::refold_stale`], [`Index::ingest_and_refold`],
//! [`Index::rebuild`]) take the fold as closures.
//!
//! # Lifecycle
//!
//! 1. [`Index::open_in_state_dir`] (or [`Index::open`]) opens `<state>/index.sqlite` with WAL,
//!    `synchronous = NORMAL` and a 5 s busy timeout. It never builds anything, and it refuses an
//!    index built by a newer Matyan ([`IndexError::NewerIndex`]). A file that is not a database
//!    gives [`IndexError::Corrupt`]: delete it with [`Index::remove_files`] and open again.
//! 2. [`Index::status`] says [`IndexStatus::Ready`], [`IndexStatus::Empty`] or
//!    [`IndexStatus::Outdated`]. The version is the pair ([`SCHEMA_VERSION`], the fold version
//!    passed to `open`), so a change to either the tables or the fold code forces a rebuild.
//! 3. Under the write lock, a non-ready index is built: [`Index::rebuild`] with every valid
//!    change file drops and creates all tables, ingests and folds everything in one
//!    transaction, with a new `epoch`. ([`Index::ensure_ready`] only builds the empty schema.)
//! 4. [`Index::check_binding`] ties the index to the manifest's project and data location
//!    (runtime.md section 3, step 5).
//!
//! # Writes
//!
//! Every SQLite write must happen under the project write lock. A refresh or a write ingests
//! and refolds in one transaction:
//!
//! ```text
//! index.ingest_and_refold(&items, now_ms, |id, changes| fold_ticket(id, changes),
//!                         |changes| fold_project(changes))?;
//! ```
//!
//! [`Index::ingest`] skips changes it already has (re-ingesting is a no-op), records each new
//! change's local `ingested_ms`, and marks the tickets it touches (and the project, for project
//! ops) *stale*. [`Index::put_ticket`] and [`Index::put_project`] store folded states and clear
//! the marks. [`Index::stale`] shows what is left, so a caller that crashed between the two can
//! catch up with [`Index::refold_stale`].
//!
//! To group several calls in one transaction, use [`Index::write`]; every mutating method joins
//! it. [`Index::read`] gives one consistent snapshot for several queries.
//!
//! # Change detection for other processes
//!
//! `meta.seq` is bumped once by each write transaction that stores changes or changes a
//! ticket or the project; tickets, changes and conflicts record the `seq` that wrote (or first
//! found) them. `meta.epoch` changes at every rebuild and [`Index::clear`]. Poll
//! [`Index::version`] (one query) to notice either.
//!
//! # Queries
//!
//! - [`Index::list`] with a [`ListQuery`] (statuses, categories, label, assignee, type, claim,
//!   dependencies done, open conflicts, changed since, IDs, text; sort; limit), returning
//!   [`TicketSummary`]s.
//! - [`Index::ready`]: `next` (format.md 8.9).
//! - [`Index::search`]: FTS5 over titles, descriptions, notes and labels, ranked by bm25.
//! - [`Index::conflicts`], [`Index::conflict`], [`Index::inbox`], [`Index::asks`],
//!   [`Index::notes`], [`Index::status_counts`], [`Index::dependents`], [`Index::dep_edges`].
//! - Raw changes: [`Index::changes_for_ticket`] and [`Index::project_changes`] in the total
//!   order of format.md section 6, [`Index::max_hlc`], [`Index::seen_vector`] (the bounded rule
//!   of format.md section 6), [`Index::known_change_ids`], [`Index::known_paths`],
//!   [`Index::known_paths_in`].
//! - Refresh bookkeeping: [`Index::dirs`], [`Index::rejected`], [`Index::pending_count`],
//!   [`Index::change_files`], [`Index::set_committed`].
//!
//! Status categories come from the stored `statuses` and `default_status` settings
//! ([`StatusCategories`]): a status that is not listed is `todo`, and a ticket whose status was
//! never set has the category of `default_status`.
//!
//! # Claims and leases
//!
//! The fold's claim has `expires_ms` in HLC time. The index also keeps the local time at which
//! this replica first stored the claiming change, so "claimed right now" can follow either
//! [`LeaseRule::Hlc`] (format.md 8.6, the default) or [`LeaseRule::LocalBounded`], which also
//! caps a lease at "first stored locally + lease" and so resists a clock far in the future
//! (ARCHITECTURE.md, Unresolved item 4).
//!
//! # Example
//!
//! ```
//! use std::collections::BTreeMap;
//! use matyan_core::validate::encode_valid;
//! use matyan_core::{Actor, ActorKind, Change, ChangeRecord, Op, ProjectState, TicketId, TicketState};
//! use matyan_index::{Index, IngestItem, ListQuery};
//!
//! let index = Index::open_in_memory(1)?;
//! assert!(index.ensure_ready()?); // new: build it, then ingest every change file
//!
//! let ticket: TicketId = "mt-7f3k9".parse()?;
//! let change = Change {
//!     v: 1,
//!     hlc: "2026-12-20T00:01:12.004Z/0".parse()?,
//!     replica: "k3m9x2q7pa".parse()?,
//!     actor: Actor {
//!         kind: ActorKind::Human,
//!         name: "alice".into(),
//!         machine: "laptop".into(),
//!         model: None,
//!         session: None,
//!         extra: BTreeMap::new(),
//!     },
//!     seen: BTreeMap::new(),
//!     ops: vec![Op::Create { ticket: ticket.clone() }],
//!     extra: BTreeMap::new(),
//! };
//! let (_path, _bytes, record) = encode_valid(&change)?;
//!
//! // The engine passes the real fold; this stand-in only marks the ticket as existing.
//! let fold_ticket = |id: &TicketId, changes: &[ChangeRecord]| {
//!     let mut state = TicketState::new(id.clone());
//!     state.exists = !changes.is_empty();
//!     state
//! };
//! let refresh = index.ingest_and_refold(
//!     &[IngestItem::new(record)],
//!     1_766_188_872_004,
//!     fold_ticket,
//!     |_changes| ProjectState::default(),
//! )?;
//! assert_eq!(refresh.ingested.tickets.len(), 1);
//! assert_eq!(index.list(&ListQuery::default())?[0].id, ticket);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod category;
mod changes;
mod db;
mod error;
mod query;
mod schema;
mod tickets;

pub use category::{Category, StatusCategories};
pub use changes::{ChangeFile, DirEntry, IngestItem, Ingested, Rejected, ReplicaInfo};
pub use db::{BUSY_TIMEOUT, ENGINE, INDEX_FILE_NAME, Index, IndexMeta, IndexStatus, IndexVersion};
pub use error::{IndexError, Result};
pub use query::{
    ClaimFilter, ClaimInfo, ConflictQuery, Inbox, LeaseRule, ListQuery, NoteQuery, ReadyQuery,
    SearchHit, Sort, StatusCount, TicketNote, TicketSummary,
};
pub use schema::SCHEMA_VERSION;
pub use tickets::{PutTicket, Refolded, Refresh, Stale};
