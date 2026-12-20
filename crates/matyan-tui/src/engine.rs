//! [`EngineBackend`]: the [`UiBackend`] on `matyan_engine`, the backend `matyan ui` runs on.
//!
//! The TUI is a long-lived client (runtime.md section 1): it keeps one [`Engine`] open, polls
//! [`Engine::refresh`] and [`Engine::version`] for other processes' writes, and writes through
//! the engine's requests, which enforce every rule (trust, statuses, human-only, cycles).
//!
//! - A save of the conflict review is one [`UpdateRequest`]: the field changes, a choice per
//!   conflict ([`Resolve`]), a comment and a forced release, all in **one change** (ui.md
//!   section 6.4).
//! - The sync key runs [`Engine::sync_with_progress`] on a background thread, on an engine of
//!   its own ([`sync_engine`]); the status bar reads [`Engine::sync_state`].

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use matyan_core::state::TicketState;
use matyan_core::{ActorKind, ChangeId, ChangeRecord, Hlc, Op, TicketId};
use matyan_engine::{
    AnswerRequest, AskDto, Choice, ClaimRequest, ConflictDto, ConflictFilter, CreateRequest,
    EditBuffer, Engine, ErrorCode, ListFilter, OpenOptions, ReleaseRequest, Resolve, SearchQuery,
    SetEdit, SyncOptions, Ticket, UpdateRequest, ViewReportKind, WriteDto, machine,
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
        // The sync side (runtime.md section 11): cheap, no refresh and no lock; git is asked
        // only when the refs moved.
        let sync = self.engine.sync_state().ok();
        let pending = match &sync {
            Some(s) => s.pending,
            None => self.engine.index().pending_count().unwrap_or(0),
        };
        StatusInfo {
            pending,
            ahead: sync.as_ref().and_then(|s| s.ahead),
            behind: sync.as_ref().and_then(|s| s.behind),
            last_fetch_ms: sync
                .as_ref()
                .and_then(|s| s.last_fetch.as_deref())
                .and_then(utc_ms),
            mode,
            remote: self.engine.remote().map(str::to_string),
            trusted: self.engine.is_trusted(),
            remote_invalid: sync
                .as_ref()
                .and_then(|s| s.refused.as_ref())
                .map(|r| r.files.len()),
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
    matyan_engine::fold::desc_base_text(changes, tid, later_change)
}

fn hlc(s: &str) -> Hlc {
    s.parse().unwrap_or_default()
}

/// Milliseconds of an RFC 3339 UTC time as the engine writes it (`last_fetch`).
fn utc_ms(s: &str) -> Option<u64> {
    format!("{s}/0").parse::<Hlc>().ok().map(|h| h.wall_ms)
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

/// The engine request of an update: every field change, the comment, the forced release and
/// a choice per conflict, written as one change.
fn request(u: &TicketUpdate) -> Result<UpdateRequest, UiError> {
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
    let resolutions = u
        .resolutions
        .iter()
        .map(|r| match r.choice {
            ResolveChoice::Keep => Resolve::new(r.conflict.clone(), Choice::Keep),
            ResolveChoice::Dismiss => Resolve::new(r.conflict.clone(), Choice::Dismiss),
            ResolveChoice::Edit => Resolve::new(r.conflict.clone(), Choice::Edit),
            // With `pick`, the engine records ours or theirs from the candidate.
            ResolveChoice::Pick(l) => Resolve::pick(r.conflict.clone(), l.to_string()),
        })
        .collect();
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
        resolutions,
        comment: u.comment.clone(),
        release_force: u.release_force,
        ..UpdateRequest::default()
    })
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
        // Hand-edited views are ingested by the engine's per-operation step, which a plain
        // `Engine::refresh` skips: a cheap read runs that step (and the refresh) first. What it
        // ingests moves the index version.
        self.engine.project_settings().map_err(err)?;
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
        let r = self.engine.update(&request(&u)?).map_err(err)?;
        Ok(report(&r.write))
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
/// [`Engine`] is one per thread) on the same manifest, and reports each step to `progress`.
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
    let mut engine = sync_engine(options, manifest)?;
    match engine.sync_with_progress(&SyncOptions::default(), &|step| progress(step)) {
        Ok(r) => Ok(sync_report(&r, None)),
        // A failed or refused sync still has a report: the box shows what was done and why.
        Err(e) if matches!(e.code, ErrorCode::Sync | ErrorCode::RemoteInvalid) => match &e.sync {
            Some(r) => Ok(sync_report(r, Some(e.message.clone()))),
            None => Err(err(e)),
        },
        Err(e) => Err(err(e)),
    }
}

/// The engine's sync report for the result box.
fn sync_report(r: &matyan_engine::SyncReport, message: Option<String>) -> SyncReport {
    use matyan_engine::SyncStatus as S;
    let status = match r.status {
        _ if r.mode == "dir" => SyncStatus::NotAvailable,
        S::Ok => SyncStatus::Ok,
        S::CommittedOnly => SyncStatus::CommittedOnly,
        S::Offline => SyncStatus::Offline,
        S::Auth => SyncStatus::Auth,
        S::Rejected => SyncStatus::Rejected,
        S::PushFailed => SyncStatus::PushFailed,
        S::PushRefused => SyncStatus::PushRefused,
        S::Error => SyncStatus::Error,
    };
    SyncReport {
        status,
        committed: r.committed as u64,
        received: r.received as u64,
        pushed: r.pushed as u64,
        received_tickets: r.received_tickets.clone(),
        new_conflicts: r.new_conflicts.iter().map(|c| c.id.clone()).collect(),
        claims_lost: r
            .claims_lost
            .iter()
            .map(|c| match &c.winner {
                Some(w) => format!("{} held by {}; {w} holds it now", c.ticket, c.actor),
                None => format!("{} held by {}; it is no longer held", c.ticket, c.actor),
            })
            .collect(),
        rejected: r
            .rejected
            .iter()
            .map(|f| InvalidFile {
                path: f.path.clone(),
                reason: if f.detail.is_empty() {
                    f.reason.clone()
                } else {
                    format!("{}: {}", f.reason, f.detail)
                },
            })
            .collect(),
        warnings: r.warnings.iter().map(|w| w.message.clone()).collect(),
        message,
        git_stderr: r
            .git_stderr
            .as_deref()
            .map(|s| s.lines().map(str::to_string).collect())
            .unwrap_or_default(),
    }
}

/// Opens the sync's engine on `manifest`: the TUI's options, short-lived.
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
    fn mixed_choices_are_one_request() {
        let mut u = TicketUpdate::new("mt-9a1cd");
        u.status = Some("blocked".into());
        u.comment = Some("why".into());
        u.release_force = true;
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
        ];
        let r = request(&u).unwrap();
        assert_eq!(r.status.as_deref(), Some("blocked"));
        assert_eq!(r.comment.as_deref(), Some("why"));
        assert!(r.release_force);
        assert_eq!(
            r.resolutions,
            vec![
                Resolve::new("cf-000000000001", Choice::Edit),
                Resolve::new("cf-000000000002", Choice::Keep),
                Resolve::pick("cf-000000000003", "b"),
            ]
        );
        assert!(r.resolve.is_empty());
    }
}
