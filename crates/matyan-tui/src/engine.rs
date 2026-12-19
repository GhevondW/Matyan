//! [`EngineBackend`]: the [`UiBackend`] on `matyan_engine`, the backend `matyan ui` runs on.
//!
//! The TUI is a long-lived client (runtime.md section 1): it keeps one [`Engine`] open, polls
//! [`Engine::refresh`] and [`Engine::version`] for other processes' writes, and writes through
//! the engine's requests, which enforce every rule (trust, statuses, human-only, cycles).
//!
//! Gaps in the engine API, worked around here (see the crate report):
//! - [`UpdateRequest`] has one `choice` and `pick` for all of its `resolve` conflicts, and no
//!   comment. A conflict review that stages different choices on one ticket is written as one
//!   change per choice; a comment and a forced release are changes of their own.
//! - There is no `sync` yet (milestone M3): the sync job reports "not available yet"
//!   ([`run_sync`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use matyan_core::causality::saw;
use matyan_core::state::TicketState;
use matyan_core::{ActorKind, ChangeId, ChangeRecord, Hlc, Op, TicketId};
use matyan_engine::{
    AnswerRequest, AskDto, Choice, ClaimRequest, ConflictDto, ConflictFilter, CreateRequest,
    EditBuffer, Engine, ListFilter, OpenOptions, ReleaseRequest, SearchQuery, SetEdit, Ticket,
    UpdateRequest, ViewReportKind, WriteDto, machine,
};
use serde_json::Value;

use crate::backend::{
    NewTicket, ResolveChoice, SyncJob, SyncProgress, TicketUpdate, UiBackend, UiError, WriteReport,
};
use crate::model::{
    AnswerInfo, AskInfo, CandidateInfo, ClaimInfo, ConflictInfo, ConflictKind, DataMode, DepInfo,
    DescTexts, FieldInfo, Gate, InboxData, InvalidData, InvalidFile, KnownProject, NoteInfo,
    ProjectInfo, Snapshot, StatusInfo, SyncReport, SyncStatus, TicketDetail, TicketSummary,
    TrustInfo,
};

/// Makes the options to open the project with (the CLI's, so the actor is the CLI's actor:
/// the human, or an agent in an agent's environment).
pub type OptionsFn = Arc<dyn Fn() -> OpenOptions + Send + Sync>;

/// The engine adapter. See the module documentation.
pub struct EngineBackend {
    engine: Engine,
    options: OptionsFn,
    /// The index version last seen, to tell whether a refresh brought anything.
    version: Option<(String, u64)>,
    /// Open `E` edits, by ticket.
    buffers: HashMap<String, EditBuffer>,
    clock_skew: bool,
}

impl std::fmt::Debug for EngineBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineBackend")
            .field("engine", &self.engine)
            .finish_non_exhaustive()
    }
}

fn err(e: matyan_engine::Error) -> UiError {
    let mut message = e.message.clone();
    if let Some(h) = &e.hint {
        message.push_str(&format!(" ({h})"));
    }
    UiError::new(e.code_str(), message)
}

fn internal(e: impl std::fmt::Display) -> UiError {
    UiError::new("E_INTERNAL", e.to_string())
}

/// The TUI's open options: long-lived, open even when the data is invalid (to show the
/// invalid-data screen), no lock-wait printing and no interactive git (the TUI owns the
/// terminal).
pub fn tui_options(mut o: OpenOptions) -> OpenOptions {
    o.long_lived = true;
    o.allow_blocked = true;
    o.lock_wait = None;
    o.git_interactive = false;
    o
}

impl EngineBackend {
    /// Opens the project with options from `options` (called again to switch projects and to
    /// open the sync's own engine).
    pub fn open(options: OptionsFn) -> Result<Self, UiError> {
        let engine = Engine::open(tui_options(options())).map_err(err)?;
        Ok(Self::from_engine(engine, options))
    }

    /// Wraps an engine the caller opened with [`tui_options`] (so its errors keep their codes).
    pub fn from_engine(engine: Engine, options: OptionsFn) -> Self {
        EngineBackend {
            engine,
            options,
            version: None,
            buffers: HashMap::new(),
            clock_skew: false,
        }
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    pub fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }

    fn remember_version(&mut self) -> bool {
        let v = self.engine.version().ok().map(|v| (v.epoch.clone(), v.seq));
        let changed = v != self.version;
        self.version = v;
        changed
    }

    fn status_info(&mut self) -> StatusInfo {
        let data = self.engine.data_string();
        let mode = if data.starts_with("dir:") {
            DataMode::Dir
        } else if data.starts_with("repo:") {
            DataMode::Repo
        } else {
            DataMode::Branch
        };
        StatusInfo {
            pending: self.engine.index().pending_count().unwrap_or(0),
            // Fetch state arrives with sync (milestone M3).
            ahead: None,
            behind: None,
            last_fetch_ms: None,
            mode,
            remote: self.engine.remote().map(str::to_string),
            trusted: self.engine.is_trusted(),
            remote_invalid: None,
            clock_skew: self.clock_skew,
            agent_mode: self.engine.actor().kind == ActorKind::Agent,
        }
    }

    /// A conflict for the screens. `state` is its ticket's state; `texts` fills in the
    /// description texts and the delete and create summaries (the detail and the review).
    fn conflict_info(
        &mut self,
        c: &ConflictDto,
        state: Option<&TicketState>,
        texts: bool,
        under: &str,
    ) -> Result<ConflictInfo, UiError> {
        let kind = match c.kind.as_str() {
            "desc" => ConflictKind::Desc,
            "claim" => ConflictKind::Claim,
            "delete" => ConflictKind::Delete,
            "create" => ConflictKind::Create,
            "cycle" => ConflictKind::Cycle,
            _ => ConflictKind::Field,
        };
        let mut candidates: Vec<CandidateInfo> = c
            .candidates
            .iter()
            .map(|x| CandidateInfo {
                op: x.op.clone(),
                hlc: x.hlc.parse().unwrap_or_default(),
                actor: x.actor.clone(),
                machine: x.actor.split('/').next().unwrap_or("").to_string(),
                ours: x.ours,
                value: x.value.clone(),
                text: None,
                deletes: kind == ConflictKind::Delete && c.result.as_deref() == Some(&x.op),
                summary: String::new(),
            })
            .collect();
        let mut result = c
            .result
            .as_ref()
            .and_then(|r| candidates.iter().position(|x| &x.op == r));
        if kind == ConflictKind::Desc && result.is_none() {
            // The later `desc` wins the overlapping hunks (format.md 8.5).
            result = candidates.len().checked_sub(1);
        }
        let now = match (&kind, &c.field, state) {
            (ConflictKind::Field, Some(f), Some(s)) => {
                Some(s.field(f).cloned().unwrap_or(Value::Null))
            }
            _ => None,
        };
        let mut info = ConflictInfo {
            id: c.id.clone(),
            kind,
            ticket: if kind == ConflictKind::Cycle {
                under.to_string()
            } else {
                c.ticket.clone()
            },
            field: c.field.clone(),
            candidates: Vec::new(),
            result,
            now,
            deleted_now: state.is_some_and(TicketState::deleted),
            desc: None,
            cycle: Vec::new(),
        };
        if kind == ConflictKind::Cycle {
            let members = c.members.clone().unwrap_or_default();
            for m in &members {
                if let Ok(s) = self.engine.ticket_state(m) {
                    for d in s.deps() {
                        if members.iter().any(|x| x == d) {
                            info.cycle.push((m.clone(), d.to_string()));
                        }
                    }
                }
            }
        }
        if texts && kind != ConflictKind::Field && kind != ConflictKind::Cycle {
            let tid = TicketId::parse(&c.ticket).map_err(internal)?;
            let changes = self
                .engine
                .index()
                .changes_for_ticket(&tid)
                .map_err(internal)?;
            for x in candidates.iter_mut() {
                let change = x.op.split('/').next().unwrap_or("");
                if kind == ConflictKind::Desc {
                    x.text = matyan_engine::fold::version_text(&changes, &tid, change);
                } else {
                    x.summary = change_summary(&changes, &tid, change);
                }
            }
            if kind == ConflictKind::Desc {
                info.desc = Some(DescTexts {
                    base: desc_base(&changes, &tid, &candidates),
                    now: state
                        .map(|s| s.description.text.clone())
                        .unwrap_or_default(),
                });
            }
        }
        info.candidates = candidates;
        Ok(info)
    }
}

/// What a change did to a ticket, for the delete and create rows: the fields it set, and so on.
fn change_summary(changes: &[ChangeRecord], tid: &TicketId, change: &str) -> String {
    let Some(rec) = changes.iter().find(|r| r.id.as_str() == change) else {
        return String::new();
    };
    let mut names: Vec<String> = Vec::new();
    for op in &rec.change.ops {
        if op.ticket() != Some(tid) {
            continue;
        }
        let n = match op {
            Op::Set { field, .. } if field == "deleted" => continue,
            Op::Set { field, .. } | Op::Add { field, .. } | Op::Remove { field, .. } => {
                field.clone()
            }
            Op::Desc { .. } => "description".into(),
            Op::Note { kind, .. } => kind.clone(),
            Op::Claim { .. } => "claim".into(),
            Op::Release { .. } => "release".into(),
            Op::Create { .. } => "create".into(),
            Op::Resolve { .. } => "resolve".into(),
            _ => continue,
        };
        if !names.contains(&n) {
            names.push(n);
        }
    }
    names.join(", ")
}

/// The common base of a description conflict: the version the later `desc` started from, if
/// its change saw that version (format.md 8.5, step 1); otherwise empty.
fn desc_base(changes: &[ChangeRecord], tid: &TicketId, candidates: &[CandidateInfo]) -> String {
    let Some(later) = candidates.last() else {
        return String::new();
    };
    let later_change = later.op.split('/').next().unwrap_or("");
    let Some(d) = changes.iter().find(|r| r.id.as_str() == later_change) else {
        return String::new();
    };
    let base = d.change.ops.iter().find_map(|op| match op {
        Op::Desc { ticket, base, .. } if ticket == tid => Some(base.clone()),
        _ => None,
    });
    match base.flatten() {
        Some(b) => match changes.iter().find(|r| r.id == b) {
            Some(rec) if saw(d, rec) => {
                matyan_engine::fold::version_text(changes, tid, b.as_str()).unwrap_or_default()
            }
            _ => String::new(),
        },
        None => String::new(),
    }
}

fn hlc(s: &str) -> Hlc {
    s.parse().unwrap_or_default()
}

fn summary_of(t: &Ticket, default_status: &str) -> TicketSummary {
    TicketSummary {
        id: t.id.clone(),
        title: t.title.clone(),
        status: t
            .status
            .clone()
            .unwrap_or_else(|| default_status.to_string()),
        category: t.category,
        priority: t.priority.map(|p| p.clamp(0, 4) as u8),
        ticket_type: t.ticket_type.clone(),
        assignee: t.assignee.clone(),
        labels: t.labels.clone(),
        holder: t
            .claim
            .as_ref()
            .filter(|c| c.active)
            .map(|c| c.actor.clone()),
        conflicts: t.open_conflicts as usize,
        asks: t.open_asks as usize,
        waiting: !t.waiting_on.is_empty(),
        deleted: t.deleted,
        updated: t.updated.as_ref().map(|s| hlc(&s.hlc)),
        updated_by: t.updated.as_ref().map(|s| s.actor.clone()),
        status_by: None,
    }
}

fn ask_info(a: &AskDto) -> AskInfo {
    AskInfo {
        id: a.id.clone(),
        hlc: hlc(&a.hlc),
        actor: a.actor.clone(),
        question: a.question.clone(),
        options: a.options.clone(),
        ticket: a.ticket.clone(),
        answer: a.answer.as_ref().map(|x| AnswerInfo {
            text: x.text.clone(),
            actor: x.actor.clone(),
            hlc: hlc(&x.hlc),
        }),
    }
}

/// The lines of the toast for a write.
fn report(w: &WriteDto) -> WriteReport {
    let mut lines = Vec::new();
    let mut skipped = Vec::new();
    let ticket = w.ticket.clone().unwrap_or_default();
    if !w.items.is_empty() {
        lines.push(format!("updated {ticket}: {}", w.items.join("; ")));
    }
    for r in &w.resolved {
        if r.skipped {
            skipped.push(r.effect.clone());
        } else {
            lines.push(format!(
                "resolved {} ({}: {})",
                r.conflict, r.choice, r.effect
            ));
        }
    }
    for c in &w.new_conflicts {
        lines.push(format!("this write overlapped: new conflict {}", c.id));
    }
    if lines.is_empty() && !w.unchanged.is_empty() {
        lines.push(format!("unchanged: {}", w.unchanged.join(", ")));
    }
    WriteReport {
        change: w.change.clone(),
        ticket: w.ticket.clone(),
        lines,
        skipped,
    }
}

fn merge(into: &mut WriteReport, more: WriteReport) {
    if more.change.is_some() {
        into.change = more.change;
    }
    if more.ticket.is_some() {
        into.ticket = more.ticket;
    }
    into.lines.extend(more.lines);
    into.skipped.extend(more.skipped);
}

/// The base request of an update: every field change, no resolutions.
fn base_request(u: &TicketUpdate) -> Result<UpdateRequest, UiError> {
    let sets = |v: &[String]| v.iter().map(|s| SetEdit::parse(s)).collect::<Vec<_>>();
    let description = match &u.description {
        Some(d) => {
            let base = match &d.base {
                Some(b) => Some(ChangeId::parse(b).map_err(internal)?),
                None => None,
            };
            Some(matyan_engine::DescriptionEdit::Replace {
                text: d.text.clone(),
                base: Some(base),
            })
        }
        None => None,
    };
    Ok(UpdateRequest {
        id: u.id.clone(),
        title: u.title.clone(),
        status: u.status.clone(),
        priority: u.priority.map(i64::from),
        assignee: u.assignee.clone(),
        ticket_type: u.ticket_type.clone(),
        deleted: u.deleted,
        labels: sets(&u.labels),
        deps: sets(&u.deps),
        links: sets(&u.links),
        fields: u.fields.clone(),
        description,
        ..UpdateRequest::default()
    })
}

fn has_changes(r: &UpdateRequest) -> bool {
    r.title.is_some()
        || r.status.is_some()
        || r.priority.is_some()
        || r.assignee.is_some()
        || r.ticket_type.is_some()
        || r.deleted.is_some()
        || !r.labels.is_empty()
        || !r.deps.is_empty()
        || !r.links.is_empty()
        || !r.fields.is_empty()
        || r.description.is_some()
}

/// A choice and a candidate label: the resolutions one engine request can carry.
type GroupKey = (Choice, Option<String>);

/// The engine requests that write an update: the field changes with the `edit` resolutions,
/// then one request per other (choice, pick).
fn plan_requests(u: &TicketUpdate) -> Result<Vec<UpdateRequest>, UiError> {
    let mut base = base_request(u)?;
    let mut edits = Vec::new();
    let mut groups: Vec<(GroupKey, Vec<String>)> = Vec::new();
    for r in &u.resolutions {
        let key = match r.choice {
            ResolveChoice::Edit => {
                edits.push(r.conflict.clone());
                continue;
            }
            ResolveChoice::Keep => (Choice::Keep, None),
            ResolveChoice::Dismiss => (Choice::Dismiss, None),
            // With `pick`, the engine records ours or theirs from the candidate.
            ResolveChoice::Pick(l) => (Choice::Ours, Some(l.to_string())),
        };
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => v.push(r.conflict.clone()),
            None => groups.push((key, vec![r.conflict.clone()])),
        }
    }
    let mut out = Vec::new();
    if has_changes(&base) || !edits.is_empty() {
        if !edits.is_empty() {
            base.resolve = edits;
            base.choice = Some(Choice::Edit);
        } else if let Some(pos) = groups
            .iter()
            .position(|((c, _), _)| matches!(c, Choice::Keep | Choice::Dismiss))
        {
            // Keep and dismiss write no value, so they can share the change.
            let ((c, _), cfs) = groups.remove(pos);
            base.resolve = cfs;
            base.choice = Some(c);
        }
        out.push(base);
    }
    for ((choice, pick), cfs) in groups {
        out.push(UpdateRequest {
            id: u.id.clone(),
            resolve: cfs,
            choice: Some(choice),
            pick,
            ..UpdateRequest::default()
        });
    }
    Ok(out)
}

/// The prefix in a manifest file (`prefix = "mt"`), for the project list.
fn manifest_prefix(path: &str) -> String {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                let (k, v) = l.split_once('=')?;
                (k.trim() == "prefix").then(|| {
                    v.split('#')
                        .next()
                        .unwrap_or("")
                        .trim()
                        .trim_matches('"')
                        .to_string()
                })
            })
        })
        .unwrap_or_default()
}

impl UiBackend for EngineBackend {
    fn gate(&mut self) -> Result<Gate, UiError> {
        if !self.engine.blocked_files().is_empty() {
            // Check again: `matyan doctor --quarantine` may have run in another terminal.
            let _ = self.engine.refresh_full();
        }
        let blocked = self.engine.blocked_files();
        if !blocked.is_empty() {
            return Ok(Gate::Invalid(InvalidData {
                files: blocked
                    .iter()
                    .map(|f| InvalidFile {
                        path: f.path.clone(),
                        reason: if f.detail.is_empty() {
                            f.reason.clone()
                        } else {
                            f.detail.clone()
                        },
                    })
                    .collect(),
            }));
        }
        if !self.engine.is_trusted() {
            let t = self.engine.trust_info().map_err(err)?;
            return Ok(Gate::Untrusted(TrustInfo {
                project: t.project,
                prefix: t.prefix,
                manifest: t.manifest,
                data: t.data,
                remote: t.remote_url.or(t.remote),
                tickets: t.tickets as usize,
                context: t.context,
            }));
        }
        Ok(Gate::Open)
    }

    fn trust(&mut self) -> Result<(), UiError> {
        self.engine.trust().map(|_| ()).map_err(err)
    }

    fn refresh(&mut self) -> Result<bool, UiError> {
        let r = self.engine.refresh().map_err(err)?;
        for w in self.engine.take_warnings() {
            if w.kind == "clock_skew" {
                self.clock_skew = true;
            }
        }
        let moved = self.remember_version();
        Ok(r.ingested > 0 || r.new_epoch || moved)
    }

    fn snapshot(&mut self) -> Result<Snapshot, UiError> {
        let settings = self.engine.project_settings().map_err(err)?;
        let list = self
            .engine
            .list(&ListFilter {
                all: true,
                deleted: true,
                ..ListFilter::default()
            })
            .map_err(err)?;
        let tickets: Vec<TicketSummary> = list
            .tickets
            .iter()
            .map(|t| summary_of(t, &settings.default_status))
            .collect();
        let inbox = self.engine.inbox().map_err(err)?;
        let mut states: BTreeMap<String, TicketState> = BTreeMap::new();
        let mut conflicts = Vec::new();
        for c in &inbox.conflicts {
            if c.kind != "cycle" && !states.contains_key(&c.ticket) {
                let s = self.engine.ticket_state(&c.ticket).map_err(err)?;
                states.insert(c.ticket.clone(), s);
            }
            let under = c
                .members
                .as_ref()
                .and_then(|m| m.first().cloned())
                .unwrap_or_else(|| c.ticket.clone());
            let state = states.get(&c.ticket).cloned();
            conflicts.push(self.conflict_info(c, state.as_ref(), false, &under)?);
        }
        let status = self.status_info();
        self.remember_version();
        Ok(Snapshot {
            project: ProjectInfo {
                project: self.engine.project().to_string(),
                prefix: self.engine.prefix().to_string(),
            },
            me: self.engine.actor_id(),
            settings,
            tickets,
            inbox: InboxData {
                asks: inbox.asks.iter().map(ask_info).collect(),
                conflicts,
                review: inbox.review.iter().map(|t| t.id.clone()).collect(),
            },
            status,
        })
    }

    fn ticket(&mut self, id: &str) -> Result<TicketDetail, UiError> {
        let full = self.engine.ticket(id).map_err(err)?;
        let id = full.ticket.id.clone();
        let state = self.engine.ticket_state(&id).map_err(err)?;
        let settings = self.engine.project_settings().map_err(err)?;
        let mut summary = summary_of(&full.ticket, &settings.default_status);
        summary.status_by = state.fields.get("status").map(|f| f.actor.clone());
        let fields = state
            .fields
            .iter()
            .map(|(k, f)| {
                (
                    k.clone(),
                    FieldInfo {
                        value: f.value.clone(),
                        actor: f.actor.clone(),
                        hlc: f.hlc,
                    },
                )
            })
            .collect();
        let t = &full.ticket;
        let dtos = self
            .engine
            .conflicts(&ConflictFilter {
                ticket: Some(id.clone()),
                ..ConflictFilter::default()
            })
            .map_err(err)?;
        let mut conflicts = Vec::new();
        for c in dtos.iter().filter(|c| !c.resolved) {
            conflicts.push(self.conflict_info(c, Some(&state), true, &id)?);
        }
        conflicts.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(TicketDetail {
            fields,
            claim: t.claim.as_ref().filter(|c| c.active).map(|c| ClaimInfo {
                holder: c.actor.clone(),
                lease_ends_ms: c.expires_ms,
            }),
            deps: t
                .deps
                .iter()
                .map(|d| DepInfo {
                    id: d.clone(),
                    status: t.dep_status.get(d).filter(|s| *s != "missing").cloned(),
                })
                .collect(),
            links: t.links.clone(),
            extra_sets: t.sets.clone(),
            description: full.description.clone(),
            description_head: full.desc_head.clone(),
            notes: full
                .notes
                .iter()
                .map(|n| NoteInfo {
                    id: n.id.clone(),
                    hlc: hlc(&n.hlc),
                    actor: n.actor.clone(),
                    kind: n.kind.clone(),
                    body: n.body.clone(),
                })
                .collect(),
            asks: full.asks.iter().map(ask_info).collect(),
            conflicts,
            summary,
        })
    }

    fn search(&mut self, words: &str) -> Result<Vec<String>, UiError> {
        let r = self
            .engine
            .search(&SearchQuery {
                text: Some(words.to_string()),
                filter: ListFilter {
                    all: true,
                    deleted: true,
                    ..ListFilter::default()
                },
            })
            .map_err(err)?;
        Ok(r.tickets.into_iter().map(|t| t.id).collect())
    }

    fn create(&mut self, t: NewTicket) -> Result<WriteReport, UiError> {
        let r = self
            .engine
            .create(&CreateRequest {
                title: t.title,
                description: t.description,
                ticket_type: t.ticket_type,
                priority: t.priority.map(i64::from),
                status: t.status,
                labels: t.labels,
                ..CreateRequest::default()
            })
            .map_err(err)?;
        let id = r.ticket.id.clone();
        Ok(WriteReport {
            change: r.write.change.clone(),
            ticket: Some(id.clone()),
            lines: vec![format!("created {id}")],
            skipped: Vec::new(),
        })
    }

    fn update(&mut self, u: TicketUpdate) -> Result<WriteReport, UiError> {
        if u.is_empty() {
            return Err(UiError::new("E_ARG", "nothing to update"));
        }
        let mut out = WriteReport::default();
        let mut changes = 0;
        for req in plan_requests(&u)? {
            let r = self.engine.update(&req).map_err(err)?;
            if r.write.change.is_some() {
                changes += 1;
            }
            merge(&mut out, report(&r.write));
        }
        if u.release_force {
            let r = self
                .engine
                .release(&ReleaseRequest {
                    id: u.id.clone(),
                    force: true,
                    ..ReleaseRequest::default()
                })
                .map_err(err)?;
            changes += usize::from(r.write.change.is_some());
            merge(&mut out, report(&r.write));
            out.lines.push(format!("released the claim on {}", u.id));
        }
        if let Some(body) = &u.comment {
            let r = self.engine.comment(&u.id, body, None).map_err(err)?;
            changes += usize::from(r.write.change.is_some());
            merge(&mut out, report(&r.write));
        }
        if changes > 1 {
            out.lines.push(format!("{changes} changes written"));
        }
        Ok(out)
    }

    fn claim(&mut self, id: &str, takeover: bool) -> Result<WriteReport, UiError> {
        let r = self
            .engine
            .claim(&ClaimRequest {
                id: id.to_string(),
                takeover,
                ..ClaimRequest::default()
            })
            .map_err(err)?;
        let mut w = report(&r.write);
        w.lines.insert(0, format!("claimed {}", r.ticket.id));
        Ok(w)
    }

    fn release(&mut self, id: &str) -> Result<WriteReport, UiError> {
        let r = self
            .engine
            .release(&ReleaseRequest {
                id: id.to_string(),
                ..ReleaseRequest::default()
            })
            .map_err(err)?;
        let mut w = report(&r.write);
        w.lines.insert(0, format!("released {}", r.ticket.id));
        Ok(w)
    }

    fn answer(&mut self, ask: &str, text: &str) -> Result<WriteReport, UiError> {
        let r = self
            .engine
            .answer(&AnswerRequest {
                ask: ask.to_string(),
                text: Some(text.to_string()),
                option: None,
            })
            .map_err(err)?;
        let mut w = report(&r.write);
        w.lines = vec![format!("answered {}: {text}", r.ask.short)];
        if r.previous.is_some() {
            w.lines
                .push("it had an answer; the last answer wins".into());
        }
        Ok(w)
    }

    fn view_text(&mut self, id: &str) -> Result<String, UiError> {
        let b = self.engine.edit_buffer(id).map_err(err)?;
        let text = b.text.clone();
        self.buffers.insert(id.to_string(), b);
        Ok(text)
    }

    fn apply_view_text(
        &mut self,
        id: &str,
        original: &str,
        edited: &str,
    ) -> Result<WriteReport, UiError> {
        let buf = match self.buffers.remove(id) {
            Some(b) if b.text == original => b,
            _ => self.engine.edit_buffer(id).map_err(err)?,
        };
        let reports = self.engine.apply_edit_buffer(&buf, edited).map_err(err)?;
        let mut out = WriteReport {
            ticket: Some(buf.ticket.clone()),
            ..WriteReport::default()
        };
        for r in reports {
            match r.kind {
                ViewReportKind::Ingested => {
                    out.change = Some(String::new());
                    out.lines
                        .push(format!("updated {} from the view", r.ticket));
                }
                _ => out.skipped.push(r.message()),
            }
        }
        Ok(out)
    }

    fn sync_job(&mut self) -> Result<SyncJob, UiError> {
        let options = Arc::clone(&self.options);
        let manifest = self.engine.manifest_path().to_path_buf();
        let dir = self.engine.data_string().starts_with("dir:");
        Ok(SyncJob::new(move |progress| {
            run_sync(&options, manifest, dir, progress)
        }))
    }

    fn projects(&mut self) -> Result<Vec<KnownProject>, UiError> {
        let env = (self.options)().env;
        let current = self.engine.manifest_path().to_string_lossy().into_owned();
        let mut seen = BTreeSet::new();
        Ok(machine::trust_entries(&env)
            .map_err(err)?
            .into_iter()
            .filter(|e| seen.insert(e.manifest.clone()))
            .map(|e| KnownProject {
                prefix: manifest_prefix(&e.manifest),
                current: e.manifest == current,
                project: e.project,
                manifest: e.manifest,
            })
            .collect())
    }

    fn changes_needed(&self, u: &TicketUpdate) -> usize {
        plan_requests(u).map_or(1, |r| r.len())
            + usize::from(u.release_force)
            + usize::from(u.comment.is_some())
    }

    fn switch_project(&mut self, manifest: &str) -> Result<(), UiError> {
        let mut o = (self.options)();
        o.manifest = Some(PathBuf::from(manifest));
        self.engine = Engine::open(tui_options(o)).map_err(err)?;
        self.version = None;
        self.buffers.clear();
        self.clock_skew = false;
        Ok(())
    }
}

/// The sync, on the background thread (runtime.md section 10). It opens its own engine (an
/// [`Engine`] is one per thread) on the same manifest.
///
/// The engine has no `sync` yet (milestone M3). To enable it, replace the `not_yet` return
/// with `engine_sync(options, manifest, progress)`, which opens the engine as shown and maps
/// the engine's report to [`SyncReport`].
fn run_sync(
    options: &OptionsFn,
    manifest: PathBuf,
    dir: bool,
    progress: SyncProgress<'_>,
) -> Result<SyncReport, UiError> {
    if dir {
        return Ok(SyncReport {
            status: SyncStatus::NotAvailable,
            message: Some("sync: not available for dir: data".into()),
            ..SyncReport::default()
        });
    }
    let _ = (options, &manifest, progress);
    Ok(SyncReport {
        status: SyncStatus::NotAvailable,
        message: Some("sync: not available yet (it comes with milestone M3)".into()),
        ..SyncReport::default()
    })
}

/// Opens the sync's engine on `manifest` (for [`run_sync`] once the engine can sync).
#[allow(dead_code)]
fn sync_engine(options: &OptionsFn, manifest: PathBuf) -> Result<Engine, UiError> {
    let mut o = tui_options(options());
    o.manifest = Some(manifest);
    o.long_lived = false;
    Engine::open(o).map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Resolution;

    #[test]
    fn mixed_choices_become_one_request_per_choice() {
        let mut u = TicketUpdate::new("mt-9a1cd");
        u.status = Some("blocked".into());
        u.resolutions = vec![
            Resolution {
                conflict: "cf-000000000001".into(),
                choice: ResolveChoice::Edit,
            },
            Resolution {
                conflict: "cf-000000000002".into(),
                choice: ResolveChoice::Keep,
            },
            Resolution {
                conflict: "cf-000000000003".into(),
                choice: ResolveChoice::Pick('b'),
            },
            Resolution {
                conflict: "cf-000000000004".into(),
                choice: ResolveChoice::Keep,
            },
        ];
        let reqs = plan_requests(&u).unwrap();
        assert_eq!(reqs.len(), 3);
        assert_eq!(reqs[0].status.as_deref(), Some("blocked"));
        assert_eq!(reqs[0].resolve, vec!["cf-000000000001"]);
        assert_eq!(reqs[0].choice, Some(Choice::Edit));
        assert_eq!(reqs[1].resolve, vec!["cf-000000000002", "cf-000000000004"]);
        assert_eq!(reqs[1].choice, Some(Choice::Keep));
        assert_eq!(reqs[2].pick.as_deref(), Some("b"));
        assert!(!has_changes(&reqs[2]));
    }

    #[test]
    fn keep_shares_the_change_of_field_edits() {
        let mut u = TicketUpdate::new("mt-9a1cd");
        u.labels = vec!["+m1".into()];
        u.resolutions = vec![Resolution {
            conflict: "cf-000000000002".into(),
            choice: ResolveChoice::Keep,
        }];
        let reqs = plan_requests(&u).unwrap();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].labels, vec![SetEdit::Add("m1".into())]);
        assert_eq!(reqs[0].choice, Some(Choice::Keep));
    }
}
