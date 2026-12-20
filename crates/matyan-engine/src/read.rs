//! Reads: get, list, search, next, inbox, conflicts, counts, settings and resume data. Every
//! public read runs the per-operation flow of runtime.md section 1 (view edits, refresh, the
//! read, views) and returns the typed results of [`crate::dto`].

use std::collections::{BTreeMap, BTreeSet};

use matyan_core::query;
use matyan_core::{Ask, Conflict, ConflictKind, Op, OpId, ReplicaId, State, TicketId, TicketState};
use matyan_index::{ClaimInfo, ConflictQuery, Index, LeaseRule, ListQuery, Sort, TicketSummary};
use matyan_store::fsutil::format_utc;
use serde::Serialize;
use serde_json::Value;

use crate::actor::same_agent;
use crate::derived::{self, Cycle};
use crate::dto::{
    AnswerDto, AskDto, CandidateDto, ClaimDto, ConflictDetail, ConflictDto, HunkDto, NoteDto,
    ResolvedByDto, StampDto, Ticket, TicketFull,
};
use crate::error::{Error, ErrorCode, Result};
use crate::fold;
use crate::ids::{self, Target, short_ask_id};
use crate::open::Engine;
use crate::settings::{self, Category, ProjectSettings};

/// Known `set` fields; others are extra fields.
pub(crate) const KNOWN_FIELDS: [&str; 6] =
    ["title", "status", "priority", "assignee", "type", "deleted"];
/// Known set fields; others are extra sets.
pub(crate) const KNOWN_SETS: [&str; 3] = ["labels", "deps", "links"];

/// Everything a read needs besides the ticket itself, computed once per operation: the folded
/// state of every ticket (each claim's end clamped to the lease rule, so that
/// `matyan_core::query` judges "claimed right now" the same way), the settings, and cycles.
pub(crate) struct ReadCtx {
    pub settings: ProjectSettings,
    pub state: State,
    pub asks: Vec<Ask>,
    pub cycles: Vec<Cycle>,
    pub replica: Option<ReplicaId>,
    pub now_ms: u64,
    pub rule: LeaseRule,
    pub summaries: BTreeMap<TicketId, TicketSummary>,
}

impl ReadCtx {
    pub(crate) fn load(
        index: &Index,
        replica: Option<ReplicaId>,
        now_ms: u64,
        rule: LeaseRule,
    ) -> Result<ReadCtx> {
        let project = index.get_project()?;
        let settings = ProjectSettings::from_project(&project);
        let all = index.list(&ListQuery {
            include_deleted: true,
            include_uncreated: true,
            sort: Sort::Id,
            ..ListQuery::default()
        })?;
        let mut tickets = BTreeMap::new();
        for s in &all {
            if let Some(mut t) = index.get_ticket(&s.id)? {
                if let (Some(c), Some(info)) = (t.claim.as_mut(), s.claim.as_ref()) {
                    c.expires_ms = info.until_ms(rule);
                }
                tickets.insert(s.id.clone(), t);
            }
        }
        let mut asks: Vec<Ask> = project.asks.values().cloned().collect();
        asks.sort_by(|a, b| (a.hlc, &a.id).cmp(&(b.hlc, &b.id)));
        let state = State { tickets, project };
        let cycles = derived::cycles(&state);
        Ok(ReadCtx {
            settings,
            state,
            asks,
            cycles,
            replica,
            now_ms,
            rule,
            summaries: all.into_iter().map(|s| (s.id.clone(), s)).collect(),
        })
    }

    pub(crate) fn category(&self, s: &TicketSummary) -> Category {
        settings::category(&self.settings, s.status.as_deref())
    }

    /// The dependency is satisfied: deleted, or done or cancelled (format.md 8.9).
    pub(crate) fn dep_done(&self, dep: &str) -> bool {
        query::dep_satisfied(&self.state, &self.settings, dep)
    }

    pub(crate) fn open_asks(&self, ticket: &TicketId) -> u32 {
        self.asks
            .iter()
            .filter(|a| a.answer.is_none() && a.ticket.as_ref() == Some(ticket))
            .count() as u32
    }

    pub(crate) fn cycles_of(&self, ticket: &str) -> impl Iterator<Item = &Cycle> {
        self.cycles.iter().filter(move |c| c.involves(ticket))
    }

    /// The holder if the claim holds now.
    pub(crate) fn active_holder<'a>(&self, s: &'a TicketSummary) -> Option<&'a str> {
        s.claimed_by_at(self.now_ms, self.rule)
    }

    /// Ready and stale work for `actor` (`matyan_core::query::ready_work`).
    pub(crate) fn ready_work(
        &self,
        actor: &str,
        labels: &[String],
        ticket_type: Option<&str>,
    ) -> query::ReadyWork {
        query::ready_work(
            &self.state,
            &self.settings,
            self.now_ms,
            actor,
            &query::ReadyFilter {
                labels: labels.to_vec(),
                ticket_type: ticket_type.map(str::to_string),
            },
        )
    }
}

/// What `get` found.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GetResult {
    Ticket(Box<TicketFull>),
    Conflict(Box<ConflictDto>),
    Ask(Box<AskDto>),
}

/// Who holds a ticket, as a `list` filter (cli.md 6.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeldFilter {
    /// This session.
    Me,
    /// Any session of this agent.
    Agent,
    /// Anyone.
    Any,
    /// Nobody.
    None,
    /// An actor ID or a prefix of one (`laptop/claude-code` matches every session).
    Actor(String),
}

impl HeldFilter {
    pub fn parse(s: &str) -> HeldFilter {
        match s {
            "me" => HeldFilter::Me,
            "agent" => HeldFilter::Agent,
            "any" => HeldFilter::Any,
            "none" => HeldFilter::None,
            other => HeldFilter::Actor(other.to_string()),
        }
    }
}

/// The order of a list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SortKey {
    /// Priority, then created.
    #[default]
    Priority,
    /// Newest update first.
    Updated,
    Created,
    Id,
}

/// The filters of `list` and `search` (cli.md 6.4, mcp.md 5.3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListFilter {
    /// Exact statuses; overrides the category default.
    pub statuses: Vec<String>,
    /// Categories; default `todo`, `active`, `blocked`, `review`.
    pub categories: Vec<Category>,
    /// A ticket must have all.
    pub labels: Vec<String>,
    pub ticket_type: Option<String>,
    pub assignee: Option<String>,
    pub held: Option<HeldFilter>,
    /// Only tickets with unresolved conflicts.
    pub conflicts: bool,
    /// Only tickets with open asks.
    pub asks: bool,
    /// Only ready work.
    pub ready: bool,
    /// Include `done` and `cancelled`.
    pub all: bool,
    /// Include deleted tickets.
    pub deleted: bool,
    pub sort: SortKey,
    pub limit: Option<usize>,
    pub offset: usize,
}

/// Counts of tickets a list left out by default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Hidden {
    pub done: u64,
    pub cancelled: u64,
    pub deleted: u64,
}

/// The result of `list` (cli.md 6.4 JSON).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ListResult {
    pub tickets: Vec<Ticket>,
    /// Matching tickets before `limit` and `offset`.
    pub total: usize,
    pub hidden: Hidden,
}

/// A search (mcp.md 5.3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchQuery {
    pub text: Option<String>,
    pub filter: ListFilter,
}

/// The result of `search` (cli.md 6.11 JSON).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchResult {
    pub tickets: Vec<Ticket>,
    pub total: usize,
    /// The best matching snippet per ticket, matches in `[` `]`.
    pub snippets: BTreeMap<String, String>,
}

/// `next` without claiming (mcp.md 5.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextQuery {
    pub limit: usize,
    pub labels: Vec<String>,
    pub ticket_type: Option<String>,
}

impl Default for NextQuery {
    fn default() -> Self {
        NextQuery {
            limit: 3,
            labels: Vec::new(),
            ticket_type: None,
        }
    }
}

/// The result of `next` (cli.md 6.10 JSON).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NextResult {
    /// Ready tickets, best first, at most `limit`.
    pub tickets: Vec<Ticket>,
    /// Ready tickets in all.
    pub ready: usize,
    /// Active tickets with no valid claim (a session died), dependencies done.
    pub stale: Vec<Ticket>,
    /// Tickets this session holds right now.
    pub holding: Vec<String>,
    /// Why nothing is ready: `ready 0 (todo 4: 3 wait on deps, 1 held by others; review 2)`.
    pub why_none: Option<String>,
}

/// The inbox (cli.md 6.12 JSON).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InboxResult {
    pub asks: Vec<AskDto>,
    pub conflicts: Vec<ConflictDto>,
    pub review: Vec<Ticket>,
}

/// Counts of the inbox.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct InboxCounts {
    pub asks: usize,
    pub conflicts: usize,
    pub review: usize,
}

/// The filters of `conflicts` (cli.md 6.13).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConflictFilter {
    /// Only this ticket (any ID form).
    pub ticket: Option<String>,
    /// Include resolved conflicts.
    pub all: bool,
    /// Only these kinds (`field`, `desc`, `claim`, `delete`, `create`, `cycle`).
    pub kinds: Vec<String>,
    /// Only conflicts first found after this index `seq` (notices, sync reports).
    pub since_seq: Option<u64>,
}

/// A config value (cli.md 6.22 JSON).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConfigValue {
    pub key: String,
    pub value: Value,
    /// The value is the default (no `config` op set it, or one set it to `null`).
    pub default: bool,
}

/// `resume` (mcp.md 5.10, cli.md 6.28).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeQuery {
    pub limit: usize,
    pub context: bool,
    /// `detail: "full"`: each ticket in full ([`HeldTicket::full`]).
    pub full: bool,
}

impl Default for ResumeQuery {
    fn default() -> Self {
        ResumeQuery {
            limit: 10,
            context: true,
            full: false,
        }
    }
}

/// One ticket of `resume`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HeldTicket {
    pub ticket: Ticket,
    /// `held` (claimed right now by this agent), `expired` (its lease ran out) or `released`.
    pub claim_state: String,
    /// The session that holds or held it.
    pub claim_actor: Option<String>,
    /// When this agent last claimed it (HLC text).
    pub claimed: Option<String>,
    /// When the claim ends or ended, RFC 3339 (for `held` and `expired`).
    pub expires: Option<String>,
    /// For `released`: when the latest release by this agent happened (HLC text), if known.
    pub released: Option<String>,
    /// The latest handoff note, by anyone.
    pub handoff: Option<NoteDto>,
    /// With [`ResumeQuery::full`]: the ticket with everything, for its G-block.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full: Option<Box<TicketFull>>,
}

/// The result of `resume` (cli.md 6.28 JSON).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResumeResult {
    pub actor: String,
    pub model: Option<String>,
    pub project: String,
    pub prefix: String,
    pub trusted: bool,
    pub held: Vec<HeldTicket>,
    pub asks: Vec<AskDto>,
    pub conflicts: Vec<ConflictDto>,
    /// The project context; `null` when untrusted or not asked for.
    pub context: Option<String>,
    /// Tickets held right now by another session of this agent.
    pub other_sessions: Vec<(String, String)>,
}

impl Engine {
    /// Runs one operation with the per-operation flow of runtime.md section 1: ingest
    /// hand-edited views, refresh, run `f`, regenerate the views if the index moved.
    pub(crate) fn op<T>(&mut self, f: impl FnOnce(&mut Engine) -> Result<T>) -> Result<T> {
        if self.op_depth > 0 {
            return f(self);
        }
        self.op_depth = 1;
        // Reset the depth on a panic too, or every later operation of a long-lived process would
        // skip the refresh, the view ingestion and the validity check.
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.op_inner(f)));
        self.op_depth = 0;
        match r {
            Ok(r) => {
                self.after_op();
                r
            }
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    fn op_inner<T>(&mut self, f: impl FnOnce(&mut Engine) -> Result<T>) -> Result<T> {
        if self.views_enabled {
            self.ingest_view_edits();
        }
        self.refresh()?;
        f(self)
    }

    fn after_op(&mut self) {
        if self.views_enabled
            && self.blocked.is_empty()
            && let Err(e) = self.regenerate_views(false)
        {
            self.warn("views", None, format!("views not regenerated: {e}"));
        }
    }

    pub(crate) fn read_ctx(&self) -> Result<ReadCtx> {
        ReadCtx::load(
            &self.index,
            self.replica.clone(),
            self.clock.now_ms(),
            self.lease_rule,
        )
    }

    // ----- building DTOs -------------------------------------------------------------------

    pub(crate) fn ticket_dto(&self, ctx: &ReadCtx, state: &TicketState) -> Result<Ticket> {
        let id = state.id.as_str();
        let summary = ctx.summaries.get(&state.id);
        let claim = summary
            .and_then(|s| s.claim.as_ref())
            .map(|c| claim_dto(ctx, c));
        let deps: Vec<String> = state.deps().map(str::to_string).collect();
        let waiting_on = deps.iter().filter(|d| !ctx.dep_done(d)).cloned().collect();
        let dep_status = deps
            .iter()
            .map(|d| {
                let st = TicketId::parse(d)
                    .ok()
                    .and_then(|id| ctx.state.tickets.get(&id))
                    .filter(|t| t.exists)
                    .map(|t| {
                        if t.deleted() {
                            "deleted".to_string()
                        } else {
                            ctx.settings.status_of(t).to_string()
                        }
                    })
                    .unwrap_or_else(|| "missing".to_string());
                (d.clone(), st)
            })
            .collect();
        let fields = state
            .fields
            .iter()
            .filter(|(k, _)| !KNOWN_FIELDS.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.value.clone()))
            .collect();
        let sets = state
            .sets
            .iter()
            .filter(|(k, _)| !KNOWN_SETS.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.iter().cloned().collect()))
            .collect();
        let updated = match state.updated {
            Some(h) => Some(StampDto {
                hlc: h.to_string(),
                actor: match &state.updated_by {
                    Some(a) => a.clone(),
                    None => self.last_actor(&state.id)?.unwrap_or_default(),
                },
            }),
            None => None,
        };
        Ok(Ticket {
            id: id.to_string(),
            title: state.title().to_string(),
            status: state.status().map(str::to_string),
            category: settings::category(&ctx.settings, state.status()),
            priority: state.field("priority").and_then(Value::as_i64),
            ticket_type: state.ticket_type().map(str::to_string),
            assignee: state.assignee().map(str::to_string),
            labels: state.labels().map(str::to_string).collect(),
            deps,
            waiting_on,
            dep_status,
            links: state.links().map(str::to_string).collect(),
            fields,
            sets,
            deleted: state.deleted(),
            claim,
            open_conflicts: (state.open_conflicts().count() + ctx.cycles_of(id).count()) as u32,
            open_asks: ctx.open_asks(&state.id),
            rev: state.updated.map(|h| h.to_string()),
            created: state.created.as_ref().map(|c| StampDto {
                hlc: c.hlc.to_string(),
                actor: c.actor.clone(),
            }),
            updated,
        })
    }

    /// The actor of the last change that touched the ticket.
    pub(crate) fn last_actor(&self, id: &TicketId) -> Result<Option<String>> {
        Ok(self
            .index
            .changes_for_ticket(id)?
            .last()
            .map(|c| c.change.actor.id()))
    }

    pub(crate) fn ticket_full_dto(&self, ctx: &ReadCtx, state: &TicketState) -> Result<TicketFull> {
        let ticket = self.ticket_dto(ctx, state)?;
        let mut conflicts = Vec::new();
        for c in &state.conflicts {
            conflicts.push(self.conflict_dto(ctx, c)?);
        }
        for c in ctx.cycles_of(state.id.as_str()) {
            conflicts.push(cycle_dto(c));
        }
        let asks = ctx
            .asks
            .iter()
            .filter(|a| a.ticket.as_ref() == Some(&state.id))
            .map(ask_dto)
            .collect();
        Ok(TicketFull {
            ticket,
            description: state.description.text.clone(),
            desc_head: state.description.head.as_ref().map(|h| h.to_string()),
            notes: state.notes.iter().map(note_dto).collect(),
            conflicts,
            asks,
        })
    }

    pub(crate) fn conflict_dto(&self, ctx: &ReadCtx, c: &Conflict) -> Result<ConflictDto> {
        let mut candidates = Vec::new();
        for (i, cand) in c.candidates.iter().enumerate() {
            let replica = self
                .index
                .change_file(&cand.op.change)?
                .map(|f| f.replica.to_string());
            let ours = replica.is_some()
                && replica.as_deref() == ctx.replica.as_ref().map(ReplicaId::as_str);
            candidates.push(CandidateDto {
                label: label(i),
                op: cand.op.to_string(),
                hlc: cand.hlc.to_string(),
                actor: cand.actor.clone(),
                replica,
                ours,
                value: if c.kind == ConflictKind::Field {
                    Some(cand.value.clone().unwrap_or(Value::Null))
                } else {
                    None
                },
            });
        }
        let resolved_by = match &c.resolved_by {
            None => None,
            Some(op) => Some(self.resolved_by(op)?),
        };
        let now = match (c.kind, &c.field) {
            (ConflictKind::Field, Some(f)) => Some(
                self.index
                    .get_ticket(&c.ticket)?
                    .and_then(|s| s.field(f).cloned())
                    .unwrap_or(Value::Null),
            ),
            _ => None,
        };
        Ok(ConflictDto {
            id: c.id.clone(),
            kind: c.kind.as_str().to_string(),
            ticket: c.ticket.to_string(),
            field: c.field.clone(),
            members: None,
            candidates,
            result: match c.kind {
                ConflictKind::Desc | ConflictKind::Create => None,
                _ => c.result.as_ref().map(OpId::to_string),
            },
            resolved: c.resolved_by.is_some(),
            resolved_by,
            now,
            detail: None,
        })
    }

    /// The detail of `get` of one conflict (mcp.md 5.2): whether the ticket is deleted now,
    /// and for a description conflict the overlapping hunks, the revision note and the
    /// candidates' texts.
    pub(crate) fn conflict_detail(&self, c: &ConflictDto) -> Result<ConflictDetail> {
        let Ok(tid) = TicketId::parse(&c.ticket) else {
            return Ok(ConflictDetail::default());
        };
        let state = self.index.get_ticket(&tid)?;
        let mut d = ConflictDetail {
            deleted: state.as_ref().is_some_and(TicketState::deleted),
            ..ConflictDetail::default()
        };
        if c.kind != "desc" {
            return Ok(d);
        }
        let (Some(a), Some(b)) = (c.candidates.first(), c.candidates.last()) else {
            return Ok(d);
        };
        let changes = self.index.changes_for_ticket(&tid)?;
        let change_of = |op: &str| op.split('/').next().unwrap_or("").to_string();
        let (ca, cb) = (change_of(&a.op), change_of(&b.op));
        let ours = fold::version_text(&changes, &tid, &ca).unwrap_or_default();
        let theirs = fold::version_text(&changes, &tid, &cb).unwrap_or_default();
        let base = fold::desc_base_text(&changes, &tid, &cb);
        let strip = |l: &&str| l.strip_suffix('\n').unwrap_or(l).to_string();
        d.hunks = matyan_core::merge3::overlaps(&base, &ours, &theirs)
            .iter()
            .map(|h| HunkDto {
                line: h.out_line + 1,
                base: h.base.iter().map(strip).collect(),
                sides: vec![
                    h.ours.iter().map(strip).collect(),
                    h.theirs.iter().map(strip).collect(),
                ],
            })
            .collect();
        let note = format!("rev:{cb}");
        d.revision_note = state
            .as_ref()
            .and_then(|s| s.notes.iter().find(|n| n.id == note))
            .map(|n| n.id.clone());
        d.texts = vec![(a.label.clone(), ours), (b.label.clone(), theirs)];
        Ok(d)
    }

    fn resolved_by(&self, op: &OpId) -> Result<ResolvedByDto> {
        let rec = self.index.get_change(&op.change)?;
        let (actor, choice) = match &rec {
            Some(r) => (
                r.change.actor.id(),
                match r.change.ops.get(op.index as usize) {
                    Some(Op::Resolve { choice, .. }) => Some(choice.clone()),
                    _ => None,
                },
            ),
            None => (String::new(), None),
        };
        Ok(ResolvedByDto {
            op: op.to_string(),
            actor,
            choice,
        })
    }

    /// Ticket DTOs for summaries, in order.
    pub(crate) fn tickets_for(&self, ctx: &ReadCtx, ids: &[TicketId]) -> Result<Vec<Ticket>> {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(state) = self.index.get_ticket(id)? {
                out.push(self.ticket_dto(ctx, &state)?);
            }
        }
        Ok(out)
    }

    // ----- IDs ---------------------------------------------------------------------------

    /// Resolves a ticket ID in any accepted form (cli.md section 1).
    pub fn resolve_ticket(&mut self, input: &str) -> Result<TicketId> {
        self.op(|e| ids::resolve_ticket(&e.index, e.prefix(), input))
    }

    pub(crate) fn resolve_ticket_now(&self, input: &str) -> Result<TicketId> {
        ids::resolve_ticket(&self.index, self.prefix(), input)
    }

    /// Resolves any ID: a ticket, a conflict (`cf-...`, cycles included) or an ask.
    pub fn resolve(&mut self, input: &str) -> Result<Target> {
        self.op(|e| e.resolve_now(input))
    }

    pub(crate) fn resolve_now(&self, input: &str) -> Result<Target> {
        let input = input.trim();
        // A project prefix may itself be `cf` or `q` (`^[a-z][a-z0-9]{0,7}$`): its ticket IDs
        // then look like conflict or ask IDs, so those forms fall back to a ticket.
        let prefix = self.prefix();
        let lower = input.to_ascii_lowercase();
        if lower.starts_with("cf-") {
            let ticket = (prefix == "cf").then(|| ids::resolve_ticket(&self.index, prefix, input));
            if let Some(Ok(id)) = ticket {
                return Ok(Target::Ticket(id));
            }
            if matyan_core::ids::is_conflict_id(&lower) {
                return Ok(Target::Conflict(lower));
            }
            if let Some(Err(e)) = ticket {
                return Err(e);
            }
            return Err(Error::arg(format!(
                "{input} is not a conflict ID (cf- and 12 hex characters)"
            )));
        }
        if input.starts_with("q-") || input.parse::<OpId>().is_ok() {
            if prefix == "q" && input.starts_with("q-") {
                let ticket = ids::resolve_ticket(&self.index, prefix, input);
                if let Ok(id) = ticket {
                    return Ok(Target::Ticket(id));
                }
                // Not in the form of an ask ID: the ticket's error says more.
                return match ids::resolve_ask(&self.index, input) {
                    Ok(ask) => Ok(Target::Ask(ask)),
                    Err(e) if e.code == ErrorCode::Arg => ticket.map(Target::Ticket),
                    Err(e) => Err(e),
                };
            }
            return ids::resolve_ask(&self.index, input).map(Target::Ask);
        }
        ids::resolve_ticket(&self.index, prefix, input).map(Target::Ticket)
    }

    // ----- reads -------------------------------------------------------------------------

    /// One ticket, conflict or ask (mcp.md 5.2, cli.md 6.5).
    pub fn get(&mut self, input: &str) -> Result<GetResult> {
        self.op(|e| match e.resolve_now(input)? {
            Target::Ticket(id) => e
                .ticket_full_now(&id)
                .map(|t| GetResult::Ticket(Box::new(t))),
            Target::Conflict(id) => e
                .conflict_now(&id)
                .map(|c| GetResult::Conflict(Box::new(c))),
            Target::Ask(id) => e.ask_now(&id).map(|a| GetResult::Ask(Box::new(a))),
        })
    }

    /// One ticket with everything.
    pub fn ticket(&mut self, input: &str) -> Result<TicketFull> {
        self.op(|e| {
            let id = e.resolve_ticket_now(input)?;
            e.ticket_full_now(&id)
        })
    }

    /// The folded state of a ticket, as stored (for clients that need more than the DTOs).
    pub fn ticket_state(&mut self, input: &str) -> Result<TicketState> {
        self.op(|e| {
            let id = e.resolve_ticket_now(input)?;
            e.index
                .get_ticket(&id)?
                .ok_or_else(|| Error::not_found(format!("no ticket {id}")))
        })
    }

    pub(crate) fn ticket_full_now(&self, id: &TicketId) -> Result<TicketFull> {
        let ctx = self.read_ctx()?;
        let state = self
            .index
            .get_ticket(id)?
            .filter(|t| t.exists)
            .ok_or_else(|| Error::not_found(format!("no ticket {id}")))?;
        self.ticket_full_dto(&ctx, &state)
    }

    pub(crate) fn ticket_now(&self, id: &TicketId) -> Result<Ticket> {
        let ctx = self.read_ctx()?;
        let state = self
            .index
            .get_ticket(id)?
            .ok_or_else(|| Error::not_found(format!("no ticket {id}")))?;
        self.ticket_dto(&ctx, &state)
    }

    /// One conflict, cycles included.
    pub fn conflict(&mut self, id: &str) -> Result<ConflictDto> {
        self.op(|e| e.conflict_now(id))
    }

    pub(crate) fn conflict_now(&self, id: &str) -> Result<ConflictDto> {
        let ctx = self.read_ctx()?;
        if let Some(c) = self.index.conflict(id)? {
            let mut dto = self.conflict_dto(&ctx, &c)?;
            dto.detail = Some(Box::new(self.conflict_detail(&dto)?));
            return Ok(dto);
        }
        if let Some(c) = ctx.cycles.iter().find(|c| c.id == id) {
            return Ok(cycle_dto(c));
        }
        Err(Error::not_found(format!("no conflict {id}")))
    }

    /// One ask.
    pub fn ask(&mut self, input: &str) -> Result<AskDto> {
        self.op(|e| {
            let id = ids::resolve_ask(&e.index, input)?;
            e.ask_now(&id)
        })
    }

    pub(crate) fn ask_now(&self, id: &OpId) -> Result<AskDto> {
        self.index
            .asks(false)?
            .iter()
            .find(|a| &a.id == id)
            .map(ask_dto)
            .ok_or_else(|| Error::not_found(format!("no ask {}", short_ask_id(id))))
    }

    /// Every ask, answered ones included.
    pub fn asks(&mut self, open_only: bool) -> Result<Vec<AskDto>> {
        self.op(|e| Ok(e.index.asks(open_only)?.iter().map(ask_dto).collect()))
    }

    /// Lists tickets (cli.md 6.4).
    pub fn list(&mut self, filter: &ListFilter) -> Result<ListResult> {
        self.op(|e| e.list_now(filter, None))
    }

    fn list_now(&self, f: &ListFilter, only: Option<&[TicketId]>) -> Result<ListResult> {
        let ctx = self.read_ctx()?;
        let me = self.actor.id();
        let ids = filter_ids(&ctx, f, &me, only)?;
        let total = ids.len();
        let page: Vec<TicketId> = ids
            .into_iter()
            .skip(f.offset)
            .take(f.limit.unwrap_or(usize::MAX))
            .collect();
        let tickets = self.tickets_for(&ctx, &page)?;
        let mut hidden = Hidden::default();
        let explicit = !f.statuses.is_empty() || !f.categories.is_empty();
        if !f.deleted || (!f.all && !explicit) {
            // Count among the tickets the other filters pass (labels, type, held, ...), so the
            // counts are what `--all` or `--deleted` would add to this list.
            let relaxed = ListFilter {
                all: true,
                deleted: true,
                sort: SortKey::Id,
                limit: None,
                offset: 0,
                ..f.clone()
            };
            for id in filter_ids(&ctx, &relaxed, &me, only)? {
                let Some(s) = ctx.summaries.get(&id) else {
                    continue;
                };
                if s.deleted {
                    if !f.deleted {
                        hidden.deleted += 1;
                    }
                    continue;
                }
                if !f.all && !explicit {
                    match ctx.category(s) {
                        Category::Done => hidden.done += 1,
                        Category::Cancelled => hidden.cancelled += 1,
                        _ => {}
                    }
                }
            }
        }
        Ok(ListResult {
            tickets,
            total,
            hidden,
        })
    }

    /// Full-text search with the filters of `list` (cli.md 6.11, mcp.md 5.3).
    pub fn search(&mut self, q: &SearchQuery) -> Result<SearchResult> {
        self.op(|e| {
            let text = q.text.as_deref().map(str::trim).filter(|t| !t.is_empty());
            let Some(text) = text else {
                let r = e.list_now(&q.filter, None)?;
                return Ok(SearchResult {
                    tickets: r.tickets,
                    total: r.total,
                    snippets: BTreeMap::new(),
                });
            };
            let hits = e
                .index
                .search(text, 10_000)
                .map_err(|err| Error::arg(format!("cannot search for {text:?}: {err}")))?;
            let order: Vec<TicketId> = hits.iter().map(|h| h.ticket.id.clone()).collect();
            let snippets: BTreeMap<String, String> = hits
                .iter()
                .map(|h| (h.ticket.id.to_string(), h.snippet.clone()))
                .collect();
            let ctx = e.read_ctx()?;
            let me = e.actor.id();
            let ids = filter_ids(&ctx, &q.filter, &me, Some(&order))?;
            let total = ids.len();
            let page: Vec<TicketId> = ids
                .into_iter()
                .skip(q.filter.offset)
                .take(q.filter.limit.unwrap_or(usize::MAX))
                .collect();
            let tickets = e.tickets_for(&ctx, &page)?;
            let snippets = snippets
                .into_iter()
                .filter(|(k, _)| tickets.iter().any(|t| &t.id == k))
                .collect();
            Ok(SearchResult {
                tickets,
                total,
                snippets,
            })
        })
    }

    /// Ready work (mcp.md 5.1 without `claim`).
    pub fn next(&mut self, q: &NextQuery) -> Result<NextResult> {
        self.op(|e| {
            let ctx = e.read_ctx()?;
            let me = e.actor.id();
            let work = ctx.ready_work(&me, &q.labels, q.ticket_type.as_deref());
            let holding: Vec<String> = ctx
                .summaries
                .values()
                .filter(|s| s.exists && !s.deleted && ctx.active_holder(s) == Some(me.as_str()))
                .map(|s| s.id.to_string())
                .collect();
            let why_none = work.ready.is_empty().then(|| why_none(&work));
            let shown: Vec<TicketId> = work.ready.iter().take(q.limit).cloned().collect();
            Ok(NextResult {
                tickets: e.tickets_for(&ctx, &shown)?,
                ready: work.ready.len(),
                stale: e.tickets_for(&ctx, &work.stale)?,
                holding,
                why_none,
            })
        })
    }

    /// The inbox (format.md 8.9, cli.md 6.12): unanswered asks, unresolved conflicts except
    /// `claim` (cycles included), tickets in a `review` status.
    pub fn inbox(&mut self) -> Result<InboxResult> {
        self.op(|e| e.inbox_now())
    }

    pub(crate) fn inbox_now(&self) -> Result<InboxResult> {
        let ctx = self.read_ctx()?;
        let inbox = query::inbox(&ctx.state, &ctx.settings);
        let mut conflicts = Vec::new();
        for id in &inbox.conflicts {
            if let Some(c) = ctx.cycles.iter().find(|c| &c.id == id) {
                conflicts.push(cycle_dto(c));
                continue;
            }
            let found = ctx
                .state
                .tickets
                .values()
                .flat_map(|t| t.conflicts.iter())
                .find(|c| &c.id == id);
            if let Some(c) = found {
                conflicts.push(self.conflict_dto(&ctx, c)?);
            }
        }
        let review_ids = sort_by_priority(&ctx, inbox.review.clone());
        let asks = inbox
            .asks
            .iter()
            .filter_map(|id| ctx.asks.iter().find(|a| &a.id == id))
            .map(ask_dto)
            .collect();
        Ok(InboxResult {
            asks,
            conflicts,
            review: self.tickets_for(&ctx, &review_ids)?,
        })
    }

    /// The inbox counts (for `status` and `prime`).
    pub fn inbox_counts(&mut self) -> Result<InboxCounts> {
        self.op(|e| {
            let i = e.inbox_now()?;
            Ok(InboxCounts {
                asks: i.asks.len(),
                conflicts: i.conflicts.len(),
                review: i.review.len(),
            })
        })
    }

    /// Conflicts of every kind, `claim` and `cycle` included (cli.md 6.13).
    pub fn conflicts(&mut self, f: &ConflictFilter) -> Result<Vec<ConflictDto>> {
        self.op(|e| e.conflicts_now(f))
    }

    pub(crate) fn conflicts_now(&self, f: &ConflictFilter) -> Result<Vec<ConflictDto>> {
        let ctx = self.read_ctx()?;
        let ticket = match &f.ticket {
            Some(t) => Some(self.resolve_ticket_now(t)?),
            None => None,
        };
        let mut kinds: BTreeSet<ConflictKind> = BTreeSet::new();
        let mut want_cycles = f.kinds.is_empty();
        for k in &f.kinds {
            match k.as_str() {
                "field" => kinds.insert(ConflictKind::Field),
                "desc" => kinds.insert(ConflictKind::Desc),
                "claim" => kinds.insert(ConflictKind::Claim),
                "delete" => kinds.insert(ConflictKind::Delete),
                "create" => kinds.insert(ConflictKind::Create),
                "cycle" => {
                    want_cycles = true;
                    false
                }
                other => {
                    return Err(Error::arg(format!(
                        "unknown conflict kind {other}; kinds are field, desc, claim, delete, \
                         create, cycle"
                    )));
                }
            };
        }
        let mut out = Vec::new();
        if f.kinds.is_empty() || !kinds.is_empty() {
            let stored = self.index.conflicts(&ConflictQuery {
                include_resolved: f.all,
                kinds: (!kinds.is_empty()).then_some(kinds),
                ticket: ticket.clone(),
                since_seq: f.since_seq,
            })?;
            for c in &stored {
                out.push(self.conflict_dto(&ctx, c)?);
            }
        }
        if want_cycles && f.since_seq.is_none() {
            for c in &ctx.cycles {
                if ticket.as_ref().is_none_or(|t| c.involves(t.as_str())) {
                    out.push(cycle_dto(c));
                }
            }
        }
        Ok(out)
    }

    /// The number of existing, non-deleted tickets per category, every category listed.
    pub fn status_counts(&mut self) -> Result<BTreeMap<String, u64>> {
        self.op(|e| {
            let ctx = e.read_ctx()?;
            let mut out: BTreeMap<String, u64> = Category::ALL
                .iter()
                .map(|c| (c.as_str().to_string(), 0))
                .collect();
            for (c, n) in query::category_counts(&ctx.state, &ctx.settings) {
                out.insert(c.as_str().to_string(), n as u64);
            }
            Ok(out)
        })
    }

    /// The project settings with defaults applied.
    pub fn project_settings(&mut self) -> Result<ProjectSettings> {
        self.op(|e| Ok(ProjectSettings::from_project(&e.index.get_project()?)))
    }

    /// The project context (`config.context`), withheld (`None`) unless the project is trusted
    /// (D17).
    pub fn project_context(&mut self) -> Result<Option<String>> {
        if !self.trusted {
            return Ok(None);
        }
        self.op(|e| Ok(ProjectSettings::from_project(&e.index.get_project()?).context))
    }

    /// When and by whom the context was last set, if ever.
    pub fn context_changed(&mut self) -> Result<Option<StampDto>> {
        self.op(|e| {
            Ok(e.index
                .get_project()?
                .config
                .get("context")
                .map(|f| StampDto {
                    hlc: f.hlc.to_string(),
                    actor: f.actor.clone(),
                }))
        })
    }

    /// One config value: what a `config` op set, else the default (cli.md 6.22). The context
    /// is withheld in an untrusted project.
    pub fn config_get(&mut self, key: &str) -> Result<ConfigValue> {
        if !matyan_core::ids::is_config_key(key) {
            return Err(Error::arg(format!(
                "{key:?} is not a config key (names joined by `.`)"
            )));
        }
        if key == "context" && !self.trusted {
            return Err(self.require_trusted().unwrap_err());
        }
        self.op(|e| {
            let project = e.index.get_project()?;
            let set = project.config(key).filter(|v| !v.is_null()).cloned();
            Ok(match set {
                Some(v) => ConfigValue {
                    key: key.to_string(),
                    value: v,
                    default: false,
                },
                None => ConfigValue {
                    key: key.to_string(),
                    value: settings::default_value(key).unwrap_or(Value::Null),
                    default: true,
                },
            })
        })
    }

    /// Every config key that is set, plus the well-known keys with their defaults.
    pub fn config_list(&mut self) -> Result<Vec<ConfigValue>> {
        let trusted = self.trusted;
        self.op(|e| {
            let project = e.index.get_project()?;
            let mut out: Vec<ConfigValue> = Vec::new();
            let mut keys: BTreeSet<String> = project.config.keys().cloned().collect();
            keys.extend(settings::WELL_KNOWN_KEYS.iter().map(|k| k.to_string()));
            for key in keys {
                if key == "context" && !trusted {
                    continue;
                }
                let set = project.config(&key).filter(|v| !v.is_null()).cloned();
                match set {
                    Some(v) => out.push(ConfigValue {
                        key,
                        value: v,
                        default: false,
                    }),
                    None => {
                        if let Some(d) = settings::default_value(&key) {
                            out.push(ConfigValue {
                                key,
                                value: d,
                                default: true,
                            });
                        }
                    }
                }
            }
            Ok(out)
        })
    }

    /// The session-start data of mcp.md 5.10 for this agent (same machine and name, any
    /// session): tickets it holds or held, its asks, open conflicts on them, the context.
    pub fn resume(&mut self, q: &ResumeQuery) -> Result<ResumeResult> {
        self.op(|e| e.resume_now(q))
    }

    fn resume_now(&self, q: &ResumeQuery) -> Result<ResumeResult> {
        let ctx = self.read_ctx()?;
        let me = self.actor.id();
        let now = ctx.now_ms;
        const DAY: u64 = 86_400_000;

        // Claims this agent made in the last 30 days: ticket -> (latest claim HLC, actor).
        let mut claimed: BTreeMap<TicketId, (matyan_core::Hlc, String)> = BTreeMap::new();
        let mut released: BTreeMap<TicketId, matyan_core::Hlc> = BTreeMap::new();
        for f in self.index.change_files()? {
            if !same_agent(&f.actor_id, &me) || f.hlc.wall_ms + 30 * DAY < now {
                continue;
            }
            let Some(rec) = self.index.get_change(&f.id)? else {
                continue;
            };
            for op in &rec.change.ops {
                match op {
                    Op::Claim { ticket, .. } => {
                        let e = claimed
                            .entry(ticket.clone())
                            .or_insert((rec.change.hlc, f.actor_id.clone()));
                        if rec.change.hlc >= e.0 {
                            *e = (rec.change.hlc, f.actor_id.clone());
                        }
                    }
                    Op::Release { ticket, .. } => {
                        let e = released.entry(ticket.clone()).or_insert(rec.change.hlc);
                        if rec.change.hlc > *e {
                            *e = rec.change.hlc;
                        }
                    }
                    _ => {}
                }
            }
        }

        let mut now_held: Vec<(u8, matyan_core::Hlc, TicketId)> = Vec::new();
        let mut held_before: Vec<(matyan_core::Hlc, TicketId)> = Vec::new();
        let mut other_sessions = Vec::new();
        for s in ctx.summaries.values().filter(|s| s.exists && !s.deleted) {
            let holder = ctx.active_holder(s);
            match holder {
                Some(h) if h == me => now_held.push((
                    0,
                    s.claim.as_ref().map(|c| c.since).unwrap_or_default(),
                    s.id.clone(),
                )),
                Some(h) if same_agent(h, &me) => {
                    other_sessions.push((s.id.to_string(), h.to_string()));
                    now_held.push((
                        1,
                        s.claim.as_ref().map(|c| c.since).unwrap_or_default(),
                        s.id.clone(),
                    ))
                }
                Some(_) => {}
                None => {
                    if let Some((h, _)) = claimed.get(&s.id)
                        && !matches!(ctx.category(s), Category::Done | Category::Cancelled)
                    {
                        held_before.push((*h, s.id.clone()));
                    }
                }
            }
        }
        now_held.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        held_before.sort_by_key(|h| std::cmp::Reverse(h.0));

        let mut held = Vec::new();
        let mut ids: Vec<TicketId> = Vec::new();
        for (_, _, id) in &now_held {
            ids.push(id.clone());
        }
        for (_, id) in &held_before {
            ids.push(id.clone());
        }
        ids.truncate(q.limit);
        for id in &ids {
            let Some(state) = self.index.get_ticket(id)? else {
                continue;
            };
            let summary = &ctx.summaries[id];
            let ticket = self.ticket_dto(&ctx, &state)?;
            let (claim_state, claim_actor, expires) = match &summary.claim {
                Some(c) if c.is_active(now, ctx.rule) => (
                    "held",
                    Some(c.holder.clone()),
                    Some(format_utc(c.until_ms(ctx.rule))),
                ),
                Some(c) if same_agent(&c.holder, &me) => (
                    "expired",
                    Some(c.holder.clone()),
                    Some(format_utc(c.until_ms(ctx.rule))),
                ),
                _ => ("released", claimed.get(id).map(|(_, a)| a.clone()), None),
            };
            let handoff = state
                .notes
                .iter()
                .rev()
                .find(|n| n.kind == "handoff")
                .map(note_dto);
            let full = if q.full {
                Some(Box::new(self.ticket_full_dto(&ctx, &state)?))
            } else {
                None
            };
            held.push(HeldTicket {
                full,
                ticket,
                claim_state: claim_state.to_string(),
                claim_actor,
                claimed: claimed.get(id).map(|(h, _)| h.to_string()),
                expires,
                released: (claim_state == "released")
                    .then(|| released.get(id).map(|h| h.to_string()))
                    .flatten(),
                handoff,
            });
        }

        let asks: Vec<AskDto> = ctx
            .asks
            .iter()
            .filter(|a| same_agent(&a.actor, &me))
            .filter(|a| match &a.answer {
                None => true,
                Some(ans) => ans.hlc.wall_ms + 7 * DAY >= now,
            })
            .rev()
            // At most 5 Q-lines; not cut in full detail (mcp.md 5.10).
            .take(if q.full { usize::MAX } else { 5 })
            .map(ask_dto)
            .collect();

        let held_set: BTreeSet<&TicketId> = ids.iter().collect();
        let mut conflicts = Vec::new();
        for c in self.index.conflicts(&ConflictQuery::default())? {
            if held_set.contains(&c.ticket) {
                conflicts.push(self.conflict_dto(&ctx, &c)?);
            }
        }
        for c in &ctx.cycles {
            if held_set.iter().any(|t| c.involves(t.as_str())) {
                conflicts.push(cycle_dto(c));
            }
        }

        Ok(ResumeResult {
            actor: me,
            model: self.actor.model.clone(),
            project: self.locs.project.clone(),
            prefix: self.prefix().to_string(),
            trusted: self.trusted,
            held,
            asks,
            conflicts,
            context: if self.trusted && q.context {
                ctx.settings.context.clone()
            } else {
                None
            },
            other_sessions,
        })
    }
}

/// `a`, `b`, ..., `z`, `aa`, ...
pub(crate) fn label(i: usize) -> String {
    let mut n = i;
    let mut s = Vec::new();
    loop {
        s.push((b'a' + (n % 26) as u8) as char);
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    s.iter().rev().collect()
}

pub(crate) fn claim_dto(ctx: &ReadCtx, c: &ClaimInfo) -> ClaimDto {
    let until = c.until_ms(ctx.rule);
    ClaimDto {
        actor: c.holder.clone(),
        since: c.since.to_string(),
        expires: format_utc(until),
        active: c.is_active(ctx.now_ms, ctx.rule),
        expires_ms: until,
    }
}

pub(crate) fn note_dto(n: &matyan_core::Note) -> NoteDto {
    NoteDto {
        id: n.id.clone(),
        kind: n.kind.clone(),
        actor: n.actor.clone(),
        hlc: n.hlc.to_string(),
        body: n.body.clone(),
    }
}

pub(crate) fn ask_dto(a: &Ask) -> AskDto {
    AskDto {
        id: a.id.to_string(),
        short: short_ask_id(&a.id),
        question: a.question.clone(),
        options: a.options.clone(),
        ticket: a.ticket.as_ref().map(|t| t.to_string()),
        actor: a.actor.clone(),
        hlc: a.hlc.to_string(),
        answer: a.answer.as_ref().map(|ans| AnswerDto {
            text: ans.text.clone(),
            actor: ans.actor.clone(),
            hlc: ans.hlc.to_string(),
            op: ans.op.to_string(),
        }),
    }
}

pub(crate) fn cycle_dto(c: &Cycle) -> ConflictDto {
    ConflictDto {
        id: c.id.clone(),
        kind: "cycle".into(),
        ticket: c.members.first().cloned().unwrap_or_default(),
        field: None,
        members: Some(c.members.clone()),
        candidates: Vec::new(),
        result: None,
        resolved: false,
        resolved_by: None,
        now: None,
        detail: None,
    }
}

/// Sorts by the order of ready work: priority (none after 4), then the first `create` in total
/// order (`matyan_core::query::work_order_key`).
fn sort_by_priority(ctx: &ReadCtx, mut ids: Vec<TicketId>) -> Vec<TicketId> {
    ids.sort_by(|a, b| {
        let key = |id: &TicketId| ctx.state.tickets.get(id).map(query::work_order_key);
        key(a).cmp(&key(b)).then(a.cmp(b))
    });
    ids
}

/// Why nothing is ready: `ready 0 (todo 4: 3 wait on deps, 1 held by others; review 2)`.
fn why_none(w: &query::ReadyWork) -> String {
    let mut parts = Vec::new();
    if w.waiting_on_deps > 0 {
        parts.push(format!("{} wait on deps", w.waiting_on_deps));
    }
    if w.held_by_others > 0 {
        parts.push(format!("{} held by others", w.held_by_others));
    }
    let todo = if parts.is_empty() {
        format!("todo {}", w.todo)
    } else {
        format!("todo {}: {}", w.todo, parts.join(", "))
    };
    format!("ready 0 ({todo}; review {})", w.review)
}

/// The IDs that pass a list filter, in its order. `only` restricts (and orders) the candidates,
/// as search results do.
fn filter_ids(
    ctx: &ReadCtx,
    f: &ListFilter,
    me: &str,
    only: Option<&[TicketId]>,
) -> Result<Vec<TicketId>> {
    let categories: Option<BTreeSet<Category>> = if !f.statuses.is_empty() {
        None
    } else if !f.categories.is_empty() {
        Some(f.categories.iter().copied().collect())
    } else if f.all {
        None
    } else {
        Some(
            [
                Category::Todo,
                Category::Active,
                Category::Blocked,
                Category::Review,
            ]
            .into_iter()
            .collect(),
        )
    };
    let ready = if f.ready {
        ctx.ready_work(me, &[], None).ready
    } else {
        Vec::new()
    };
    let ready: BTreeSet<&TicketId> = ready.iter().collect();
    let pass = |s: &TicketSummary| -> bool {
        if !s.exists || (s.deleted && !f.deleted) {
            return false;
        }
        if !f.statuses.is_empty() && !s.status.as_ref().is_some_and(|st| f.statuses.contains(st)) {
            return false;
        }
        if let Some(c) = &categories
            && !c.contains(&ctx.category(s))
        {
            return false;
        }
        if !f.labels.iter().all(|l| s.labels.contains(l)) {
            return false;
        }
        if f.ticket_type
            .as_ref()
            .is_some_and(|t| s.ticket_type.as_ref() != Some(t))
        {
            return false;
        }
        if f.assignee
            .as_ref()
            .is_some_and(|a| s.assignee.as_ref() != Some(a))
        {
            return false;
        }
        let holder = ctx.active_holder(s);
        let held_ok = match &f.held {
            None => true,
            Some(HeldFilter::Me) => holder == Some(me),
            Some(HeldFilter::Agent) => holder.is_some_and(|h| same_agent(h, me)),
            Some(HeldFilter::Any) => holder.is_some(),
            Some(HeldFilter::None) => holder.is_none(),
            Some(HeldFilter::Actor(p)) => holder.is_some_and(|h| {
                h == p || h.starts_with(&format!("{p}#")) || crate::actor::agent_prefix(h) == p
            }),
        };
        if !held_ok {
            return false;
        }
        if f.conflicts && s.open_conflicts == 0 && ctx.cycles_of(s.id.as_str()).next().is_none() {
            return false;
        }
        if f.asks && ctx.open_asks(&s.id) == 0 {
            return false;
        }
        if f.ready && !ready.contains(&s.id) {
            return false;
        }
        true
    };
    let mut ids: Vec<TicketId> = match only {
        Some(order) => order
            .iter()
            .filter(|id| ctx.summaries.get(*id).is_some_and(&pass))
            .cloned()
            .collect(),
        None => ctx
            .summaries
            .values()
            .filter(|s| pass(s))
            .map(|s| s.id.clone())
            .collect(),
    };
    if only.is_none() {
        match f.sort {
            SortKey::Priority => ids = sort_by_priority(ctx, ids),
            SortKey::Created => ids
                .sort_by(|a, b| (ctx.summaries[a].created, a).cmp(&(ctx.summaries[b].created, b))),
            SortKey::Updated => ids
                .sort_by(|a, b| (ctx.summaries[b].updated, b).cmp(&(ctx.summaries[a].updated, a))),
            SortKey::Id => ids.sort(),
        }
    }
    Ok(ids)
}

impl From<ErrorCode> for Error {
    fn from(code: ErrorCode) -> Self {
        Error::new(code, code.as_str())
    }
}
