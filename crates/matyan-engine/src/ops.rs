//! The write operations clients call: create, update (fields, sets, description, delete,
//! conflict resolution), comment, handoff, claim, release, next with claim, ask, answer and
//! config. Each is one change through the write path, with the rules of mcp.md section 3.
//!
//! IDs in requests are given as clients receive them (any form of cli.md section 1); the
//! engine resolves them under the write lock.

use std::collections::{BTreeMap, BTreeSet};

use matyan_core::{ActorKind, ChangeId, Conflict, ConflictKind, Op, OpId, TicketId, TicketState};
use matyan_index::ClaimInfo;
use serde::Serialize;
use serde_json::Value;

use crate::actor::same_agent;
use crate::diff::{item_value, note_excerpt, set_item};
use crate::dto::{AnswerDto, AskDto, ConflictDto, ResolvedDto, Ticket, TicketFull, WriteDto};
use crate::error::{Error, ErrorCode, Result};
use crate::fold;
use crate::ids::{self, short_ask_id};
use crate::open::Engine;
use crate::read::{KNOWN_FIELDS, KNOWN_SETS, NextQuery, ReadCtx};
use crate::settings::{self, Category};
use crate::write::{Committed, Plan, check_values};

// ----- requests and results -----------------------------------------------------------------

/// Stale-write guards (mcp.md 3.9).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Guards {
    /// The ticket's revision as the caller last read it.
    pub if_rev: Option<String>,
    /// The status the caller expects now.
    pub if_status: Option<String>,
}

/// One element added to or removed from a set field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetEdit {
    Add(String),
    Remove(String),
}

impl SetEdit {
    /// `+x` adds, `-x` removes; a bare `x` adds.
    pub fn parse(s: &str) -> SetEdit {
        if let Some(r) = s.strip_prefix('-') {
            SetEdit::Remove(r.to_string())
        } else {
            SetEdit::Add(s.strip_prefix('+').unwrap_or(s).to_string())
        }
    }
}

/// An exact replacement in the description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub old: String,
    pub new: String,
}

/// A description change (mcp.md 5.7: at most one per call).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DescriptionEdit {
    /// The whole new text. `base` is the head the caller last saw (mcp.md 3.6); `None` uses the
    /// current head.
    Replace {
        text: String,
        base: Option<Option<ChangeId>>,
    },
    /// Text added at the end after one blank line.
    Append(String),
    /// Exact replacements applied in order.
    Edits(Vec<TextEdit>),
}

/// A conflict choice (mcp.md 3.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    Keep,
    Ours,
    Theirs,
    Edit,
    Dismiss,
}

impl Choice {
    pub fn parse(s: &str) -> Result<Choice> {
        match s {
            "keep" => Ok(Choice::Keep),
            "ours" => Ok(Choice::Ours),
            "theirs" => Ok(Choice::Theirs),
            "edit" => Ok(Choice::Edit),
            "dismiss" => Ok(Choice::Dismiss),
            other => Err(Error::arg(format!(
                "unknown choice {other}; choose keep, ours, theirs, edit or dismiss"
            ))),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Choice::Keep => "keep",
            Choice::Ours => "ours",
            Choice::Theirs => "theirs",
            Choice::Edit => "edit",
            Choice::Dismiss => "dismiss",
        }
    }
}

/// `create` (mcp.md 5.6, cli.md 6.3).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CreateRequest {
    pub title: String,
    pub description: Option<String>,
    pub ticket_type: Option<String>,
    pub priority: Option<i64>,
    pub status: Option<String>,
    pub labels: Vec<String>,
    /// Tickets this one waits for.
    pub deps: Vec<String>,
    /// Tickets that wait for this one.
    pub blocks: Vec<String>,
    /// `<kind>:<target>`.
    pub links: Vec<String>,
    pub discovered_from: Option<String>,
    pub assignee: Option<String>,
    /// Also claim it, with the start rule unless `no_start`.
    pub claim: bool,
    pub lease_s: Option<u32>,
    pub no_start: bool,
}

/// `update` (mcp.md 5.7, cli.md 6.6).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UpdateRequest {
    pub id: String,
    pub title: Option<String>,
    pub status: Option<String>,
    pub priority: Option<i64>,
    /// `Some(None)` clears it.
    pub assignee: Option<Option<String>>,
    pub ticket_type: Option<String>,
    /// `true` deletes (tombstone), `false` restores.
    pub deleted: Option<bool>,
    pub labels: Vec<SetEdit>,
    pub deps: Vec<SetEdit>,
    pub links: Vec<SetEdit>,
    /// Extra fields; `null` clears one.
    pub fields: BTreeMap<String, Value>,
    pub description: Option<DescriptionEdit>,
    /// Conflict IDs on this ticket to resolve, all with `choice` and `pick` (the form of the
    /// MCP tool's and the CLI's parameters).
    pub resolve: Vec<String>,
    pub choice: Option<Choice>,
    /// A candidate label (`a`, `b`, ...).
    pub pick: Option<String>,
    /// More conflicts to resolve, each with its own choice and pick (the TUI's review stages
    /// a choice per row). Written in the same change as `resolve`.
    pub resolutions: Vec<Resolve>,
    /// A `comment` note written in the same change (the reason of a returned review, for
    /// example).
    pub comment: Option<String>,
    /// Release the ticket's claim in the same change, whoever holds it (`release` with
    /// `force`; the claim rules of mcp.md 3.4 decide who may), with the release rule unless the
    /// update sets the status.
    pub release_force: bool,
    pub guards: Guards,
}

/// One conflict to resolve with its own choice (mcp.md 3.7).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolve {
    pub conflict: String,
    /// `None`: `edit` when the update changes anything else, `keep` otherwise.
    pub choice: Option<Choice>,
    /// A candidate label (`a`, `b`, ...); replaces `ours`/`theirs`.
    pub pick: Option<String>,
}

impl Resolve {
    pub fn new(conflict: impl Into<String>, choice: Choice) -> Self {
        Resolve {
            conflict: conflict.into(),
            choice: Some(choice),
            pick: None,
        }
    }

    /// Takes the candidate with this label.
    pub fn pick(conflict: impl Into<String>, label: impl Into<String>) -> Self {
        Resolve {
            conflict: conflict.into(),
            choice: None,
            pick: Some(label.into()),
        }
    }
}

/// What a claim did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ClaimKind {
    Claimed,
    Renewed,
    TookOver { from: String },
}

/// A status set by a claim, release, handoff or ask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StatusChange {
    pub from: Option<String>,
    pub to: Option<String>,
}

impl StatusChange {
    pub fn changed(&self) -> bool {
        self.from != self.to
    }
}

/// The result of `create`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CreateResult {
    pub write: WriteDto,
    pub ticket: Ticket,
    /// The lease, when the ticket was also claimed.
    pub claimed_lease_s: Option<u32>,
}

/// The result of `update`, `comment`, `config set` and `resolve`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UpdateResult {
    pub write: WriteDto,
    pub ticket: Option<Ticket>,
    /// The ticket's description head after the write, when the write changed the description
    /// (it wrote a `desc` op). A session records it as its description base (mcp.md 3.6).
    pub desc_head: Option<String>,
}

/// `claim` (mcp.md 5.4).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaimRequest {
    pub id: String,
    pub lease_s: Option<u32>,
    pub takeover: bool,
    /// Don't apply the start rule.
    pub no_start: bool,
    pub guards: Guards,
}

/// The result of `claim`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClaimResult {
    pub write: WriteDto,
    pub ticket: Ticket,
    pub claim: ClaimKind,
    pub status: Option<StatusChange>,
    pub lease_s: u32,
    /// The project has a remote and the claim hasn't been pushed: other machines see it only
    /// after the next sync.
    pub local_until_sync: bool,
    /// With `sync_before_claim`: what the syncs around the claim did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync: Option<crate::sync_claim::ClaimSync>,
}

/// `release` (mcp.md 5.5).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReleaseRequest {
    pub id: String,
    pub force: bool,
    pub status: Option<String>,
    pub guards: Guards,
}

/// The result of `release`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReleaseResult {
    pub write: WriteDto,
    pub ticket: Ticket,
    pub status: StatusChange,
}

/// `handoff` (mcp.md 5.9).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HandoffRequest {
    pub id: String,
    pub body: String,
    pub release: bool,
    pub status: Option<String>,
    pub guards: Guards,
}

/// The result of `handoff`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HandoffResult {
    pub write: WriteDto,
    pub ticket: Ticket,
    /// Released, with its status change.
    pub released: Option<StatusChange>,
    /// `release` was asked but this session isn't the holder: the holder, or `None` when the
    /// ticket is not held.
    pub not_released: Option<Option<String>>,
    /// The status set without a release.
    pub status: Option<StatusChange>,
}

/// `ask_human` (mcp.md 5.11).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AskRequest {
    pub question: String,
    pub options: Vec<String>,
    pub ticket: Option<String>,
    /// Also set the ticket to the first `blocked` status.
    pub block: bool,
}

/// The result of `ask`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AskResult {
    pub write: WriteDto,
    pub ask: AskDto,
    pub blocked: Option<StatusChange>,
}

/// `answer` (cli.md 6.16): free text, or option `n` counted from 1.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnswerRequest {
    pub ask: String,
    pub text: Option<String>,
    pub option: Option<usize>,
}

/// The result of `answer`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AnswerResult {
    pub write: WriteDto,
    pub ask: AskDto,
    /// The answer this one replaced.
    pub previous: Option<AnswerDto>,
}

/// `next` with `claim` (mcp.md 5.1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NextClaimRequest {
    pub query: NextQuery,
    pub lease_s: Option<u32>,
    pub no_start: bool,
}

/// The result of `next` with `claim`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NextClaimResult {
    /// `None` when nothing was ready.
    pub claim: Option<ClaimResult>,
    pub ticket: Option<TicketFull>,
    /// Ready tickets besides the claimed one.
    pub ready: usize,
    pub why_none: Option<String>,
    pub holding: Vec<String>,
}

// ----- plan helpers -------------------------------------------------------------------------

impl Plan<'_> {
    pub(crate) fn is_agent(&self) -> bool {
        self.actor.kind == ActorKind::Agent
    }

    pub(crate) fn resolve(&self, input: &str) -> Result<TicketId> {
        ids::resolve_ticket(self.index, &self.prefix, input)
    }

    pub(crate) fn state(&self, id: &TicketId) -> Result<TicketState> {
        self.index
            .get_ticket(id)?
            .filter(|t| t.exists)
            .ok_or_else(|| Error::not_found(format!("no ticket {id}")))
    }

    pub(crate) fn claim_info(&self, id: &TicketId) -> Result<Option<ClaimInfo>> {
        Ok(self.index.summary(id)?.and_then(|s| s.claim))
    }

    /// `E_UNKNOWN_STATUS` and `E_HUMAN_ONLY` (mcp.md 3.3).
    pub(crate) fn check_status(&self, status: &str) -> Result<()> {
        if !self.settings.is_known_status(status) {
            return Err(Error::new(
                ErrorCode::UnknownStatus,
                format!(
                    "{status} is not a status of this project; statuses: {}",
                    settings::status_names(&self.settings)
                ),
            ));
        }
        if self.is_agent() && self.settings.is_human_only(status) {
            return Err(Error::new(
                ErrorCode::HumanOnly,
                format!("only a human may set status {status}"),
            )
            .with_hint(format!(
                "move it to {} instead, or ask_human",
                settings::first_of(&self.settings, Category::Review)
            )));
        }
        Ok(())
    }

    /// Checks `if_rev` and `if_status` against the current state (mcp.md 3.9).
    pub(crate) fn check_guards(
        &self,
        id: &TicketId,
        state: &TicketState,
        g: &Guards,
    ) -> Result<()> {
        if let Some(rev) = &g.if_rev {
            let want: matyan_core::Hlc = rev
                .parse()
                .map_err(|_| Error::arg(format!("if_rev {rev:?} is not an HLC")))?;
            let changes = self.index.changes_for_ticket(id)?;
            let last = changes.iter().rposition(|c| c.change.hlc == want);
            let stale = match last {
                None => Some(format!(
                    "{id} has no change at rev {rev}; it is now at rev {}",
                    state.updated.map(|h| h.to_string()).unwrap_or_default()
                )),
                Some(k) => {
                    let later: Vec<_> = changes[k + 1..]
                        .iter()
                        .filter(|c| c.change.actor.id() != self.actor_id)
                        .collect();
                    if later.is_empty() {
                        None
                    } else {
                        let before = fold::fold_ticket(id, &changes[..=k]);
                        let items = crate::diff::diff_items(&before, state);
                        let mut by: Vec<String> =
                            later.iter().map(|c| c.change.actor.id()).collect();
                        by.dedup();
                        Some(format!(
                            "{id} changed after rev {rev} by {}: {}",
                            by.join(", "),
                            if items.is_empty() {
                                "no visible change".to_string()
                            } else {
                                items.join("; ")
                            }
                        ))
                    }
                }
            };
            if let Some(msg) = stale {
                return Err(Error::new(ErrorCode::Stale, msg)
                    .with_hint("retry with the new rev if still right"));
            }
        }
        if let Some(st) = &g.if_status
            && state.status() != Some(st.as_str())
        {
            return Err(Error::new(
                ErrorCode::Stale,
                format!(
                    "{id} has status {}, not {st}",
                    state.status().unwrap_or("null")
                ),
            )
            .with_hint("retry with the new rev if still right"));
        }
        Ok(())
    }

    /// Automatic renewal (mcp.md 3.4): when this session holds the ticket and less than half
    /// of its lease remains, a renewing claim with the lease it last used. "Holds" is the
    /// fold's holder, so a lease that ran out with no successor is renewed too, as `claim`
    /// renews it.
    pub(crate) fn auto_renew(&mut self, id: &TicketId) -> Result<()> {
        let Some(c) = self.claim_info(id)? else {
            return Ok(());
        };
        if c.holder != self.actor_id {
            return Ok(());
        }
        let Some(state) = self.index.get_ticket(id)? else {
            return Ok(());
        };
        let Some(claim) = state.claim else {
            return Ok(());
        };
        let last_wall = self
            .index
            .get_change(&claim.last_change)?
            .map(|r| r.change.hlc.wall_ms)
            .unwrap_or(c.since.wall_ms);
        let lease_ms = claim.expires_ms.saturating_sub(last_wall);
        let left = c.until_ms(self.lease_rule).saturating_sub(self.now_ms);
        if left * 2 < lease_ms {
            let lease_s = ((lease_ms / 1000) as u32).clamp(60, 86_400);
            self.ops.push(Op::Claim {
                ticket: id.clone(),
                lease_s,
                takeover: false,
            });
        }
        Ok(())
    }

    fn set(&mut self, id: &TicketId, field: &str, value: Value) {
        self.ops.push(Op::Set {
            ticket: id.clone(),
            field: field.into(),
            value,
        });
    }

    /// Cycle check for a new dependency `from -> to` (mcp.md 5.7, `E_CYCLE`).
    fn check_no_cycle(
        &self,
        from: &TicketId,
        to: &TicketId,
        extra: &[(String, String)],
    ) -> Result<()> {
        let mut edges: Vec<(String, String)> = self
            .index
            .dep_edges()?
            .into_iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        edges.extend(extra.iter().cloned());
        let live = |t: &str| {
            TicketId::parse(t)
                .ok()
                .and_then(|id| self.index.summary(&id).ok().flatten())
                .is_some_and(|s| s.exists && !s.deleted)
        };
        // The ticket being created (the source of the `extra` edges) is live too.
        let fresh = |t: &str| t == from.as_str() || extra.iter().any(|(a, _)| a == t);
        let edges: Vec<(String, String)> = edges
            .into_iter()
            .filter(|(a, b)| (live(a) || fresh(a)) && (live(b) || fresh(b)))
            .collect();
        if from == to {
            return Err(Error::new(
                ErrorCode::Cycle,
                format!("{from} cannot depend on itself"),
            ));
        }
        if let Some(path) = crate::derived::path(&edges, to.as_str(), from.as_str()) {
            let mut cycle = vec![from.to_string()];
            cycle.extend(path);
            return Err(Error::new(
                ErrorCode::Cycle,
                format!("{from} -> {to} would close a cycle: {}", cycle.join(" -> ")),
            ));
        }
        Ok(())
    }
}

fn check_lease(lease: u32) -> Result<()> {
    if (60..=86_400).contains(&lease) {
        Ok(())
    } else {
        Err(Error::arg(format!(
            "lease must be 60 to 86400 seconds, not {lease}"
        )))
    }
}

fn check_title(t: &str) -> Result<()> {
    let n = t.chars().count();
    if n == 0 || n > 200 || t.contains(['\n', '\r']) {
        Err(Error::arg(
            "a title is 1 to 200 characters with no line breaks",
        ))
    } else {
        Ok(())
    }
}

fn check_priority(p: i64) -> Result<()> {
    if (0..=4).contains(&p) {
        Ok(())
    } else {
        Err(Error::arg(format!("priority must be 0 to 4, not {p}")))
    }
}

fn check_name(what: &str, s: &str) -> Result<()> {
    if matyan_core::ids::is_name(s) {
        Ok(())
    } else {
        Err(Error::arg(format!(
            "{what} {s:?} must be a name (^[a-z][a-z0-9_]{{0,31}}$)"
        )))
    }
}

/// A human-readable remaining duration: `45s`, `29m`, `2h05m`, `3d`.
pub fn format_dur(ms: u64) -> String {
    let s = ms / 1000;
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else if s < 86_400 {
        format!("{}h{:02}m", s / 3600, (s % 3600) / 60)
    } else {
        format!("{}d", s / 86_400)
    }
}

/// What a claim plan decided.
struct ClaimPlan {
    kind: ClaimKind,
    status: Option<StatusChange>,
    lease_s: u32,
}

/// The claim rules of mcp.md 3.4 (cli.md: a human may take over any claim), under the lock.
fn plan_claim(
    p: &mut Plan<'_>,
    id: &TicketId,
    lease: Option<u32>,
    takeover: bool,
    no_start: bool,
) -> Result<ClaimPlan> {
    let state = p.state(id)?;
    if state.deleted() {
        return Err(
            Error::new(ErrorCode::Deleted, format!("{id} is deleted")).with_hint(format!(
                "update {{\"id\":\"{id}\",\"deleted\":false}} restores it"
            )),
        );
    }
    let lease_s = lease.unwrap_or(p.settings.lease_s);
    check_lease(lease_s)?;
    let me = p.actor_id.clone();
    let human = !p.is_agent();
    let info = p.claim_info(id)?;
    let (kind, takeover_flag) = match &info {
        Some(c) if c.holder == me => (ClaimKind::Renewed, false),
        Some(c) if c.is_active(p.now_ms, p.lease_rule) => {
            let left = format_dur(c.until_ms(p.lease_rule).saturating_sub(p.now_ms));
            if takeover && (same_agent(&c.holder, &me) || human) {
                (
                    ClaimKind::TookOver {
                        from: c.holder.clone(),
                    },
                    true,
                )
            } else {
                let hint = if same_agent(&c.holder, &me) {
                    format!(
                        "if that session has ended, claim {{\"id\":\"{id}\",\"takeover\":true}}"
                    )
                } else if human {
                    format!("matyan claim {id} --takeover")
                } else if takeover {
                    "taking a claim from someone else is the human's call (matyan claim \
                     --takeover); call next for other ready work"
                        .to_string()
                } else {
                    "call next for other ready work".to_string()
                };
                return Err(Error::new(
                    ErrorCode::Claimed,
                    format!("{id} is held by {} (lease {left} left)", c.holder),
                )
                .with_hint(hint));
            }
        }
        // The lease ran out (locally): claim it; `takeover` makes the claim win even if the
        // fold, in HLC time, still sees the old lease running.
        Some(_) => (ClaimKind::Claimed, true),
        None => (ClaimKind::Claimed, false),
    };
    let mut status = None;
    if !no_start && settings::category(&p.settings, state.status()) == Category::Todo {
        let to = settings::first_of(&p.settings, Category::Active);
        p.check_status(&to)?;
        if state.status() != Some(to.as_str()) {
            p.set(id, "status", Value::String(to.clone()));
            status = Some(StatusChange {
                from: state.status().map(str::to_string),
                to: Some(to),
            });
        }
    }
    p.ops.push(Op::Claim {
        ticket: id.clone(),
        lease_s,
        takeover: takeover_flag,
    });
    Ok(ClaimPlan {
        kind,
        status,
        lease_s,
    })
}

/// The release rule (mcp.md 3.4): an `active` ticket goes back to `default_status` unless a
/// status is given.
fn release_status(
    p: &mut Plan<'_>,
    id: &TicketId,
    state: &TicketState,
    status: Option<&str>,
) -> Result<StatusChange> {
    let from = state.status().map(str::to_string);
    let to = match status {
        Some(s) => {
            p.check_status(s)?;
            Some(s.to_string())
        }
        None if settings::category(&p.settings, state.status()) == Category::Active => {
            let d = p.settings.default_status.clone();
            if !p.settings.is_known_status(&d) {
                return Err(Error::new(
                    ErrorCode::UnknownStatus,
                    format!("default_status {d} is not a status of this project"),
                ));
            }
            // The release rule writes `set status` too (mcp.md 3.3: every path).
            p.check_status(&d)?;
            Some(d)
        }
        None => from.clone(),
    };
    if to != from
        && let Some(t) = &to
    {
        p.set(id, "status", Value::String(t.clone()));
    }
    Ok(StatusChange { from, to })
}

/// What a resolution of one conflict writes and says.
struct Resolution {
    conflict: String,
    choice: String,
    skipped: bool,
    effect: String,
}

// ----- engine operations --------------------------------------------------------------------

impl Engine {
    /// Fills an `E_STALE` error's `current` with the ticket as it is now.
    fn attach_current(&self, mut e: Error, id: Option<&TicketId>) -> Error {
        if e.code == ErrorCode::Stale
            && e.current.is_none()
            && let Some(id) = id
            && let Ok(t) = self.ticket_full_now(id)
        {
            e.current = Some(Box::new(t));
        }
        e
    }

    /// Builds the `Write` result of a commit.
    fn write_dto<T>(
        &self,
        c: &Committed<T>,
        ticket: Option<&TicketId>,
        items: Vec<String>,
        unchanged: Vec<String>,
        resolved: Vec<ResolvedDto>,
    ) -> Result<WriteDto> {
        let mut new_conflicts: Vec<ConflictDto> = Vec::new();
        if !c.new_conflicts.is_empty() {
            // Loading the context reads every ticket's state: only when there is a conflict
            // to describe.
            let ctx = self.read_ctx()?;
            for id in &c.new_conflicts {
                if let Some(conf) = self.index.conflict(id)? {
                    new_conflicts.push(self.conflict_dto(&ctx, &conf)?);
                }
            }
        }
        let rev = match ticket {
            Some(t) => self
                .index
                .get_ticket(t)?
                .and_then(|s| s.updated)
                .map(|h| h.to_string()),
            None => None,
        };
        Ok(WriteDto {
            change: c.change.as_ref().map(|c| c.to_string()),
            ticket: ticket.map(|t| t.to_string()),
            items,
            resolved,
            new_conflicts,
            rev,
            unchanged,
        })
    }

    /// Creates a ticket (mcp.md 5.6): one change with `create`, `title`, `status`, `priority`,
    /// `type`, the sets, the description, the `add deps` ops on `blocks` tickets, and the claim.
    pub fn create(&mut self, req: &CreateRequest) -> Result<CreateResult> {
        check_title(&req.title)?;
        if let Some(p) = req.priority {
            check_priority(p)?;
        }
        if let Some(t) = &req.ticket_type {
            check_name("type", t)?;
        }
        if let Some(s) = &req.status {
            check_name("status", s)?;
        }
        if let Some(l) = req.lease_s {
            check_lease(l)?;
        }
        let random = self.random.clone();
        let prefix = self.prefix().to_string();
        self.op(|e| {
            let c = e.commit(|p| {
                let status = req
                    .status
                    .clone()
                    .unwrap_or_else(|| p.settings.default_status.clone());
                p.check_status(&status)?;
                let deps: Vec<TicketId> = req
                    .deps
                    .iter()
                    .map(|d| p.resolve(d))
                    .collect::<Result<_>>()?;
                let blocks: Vec<TicketId> = req
                    .blocks
                    .iter()
                    .map(|d| p.resolve(d))
                    .collect::<Result<_>>()?;
                let from = req
                    .discovered_from
                    .as_deref()
                    .map(|d| p.resolve(d))
                    .transpose()?;
                let index = p.index;
                let id =
                    ids::new_ticket_id(&prefix, &random, |id| Ok(index.summary(id)?.is_some()))?;
                // A new ticket N closes a cycle if some ticket it blocks is reachable from a
                // ticket it depends on.
                let extra: Vec<(String, String)> = deps
                    .iter()
                    .map(|d| (id.to_string(), d.to_string()))
                    .collect();
                for b in &blocks {
                    p.check_no_cycle(b, &id, &extra)?;
                }
                let mut status = status;
                let claim = req.claim;
                if claim
                    && !req.no_start
                    && settings::category(&p.settings, Some(&status)) == Category::Todo
                {
                    status = settings::first_of(&p.settings, Category::Active);
                    p.check_status(&status)?;
                }
                p.ops.push(Op::Create { ticket: id.clone() });
                p.set(&id, "title", Value::String(req.title.clone()));
                p.set(&id, "status", Value::String(status));
                p.set(&id, "priority", Value::from(req.priority.unwrap_or(2)));
                p.set(
                    &id,
                    "type",
                    Value::String(req.ticket_type.clone().unwrap_or_else(|| "task".into())),
                );
                if let Some(a) = &req.assignee {
                    p.set(&id, "assignee", Value::String(a.clone()));
                }
                let add = |p: &mut Plan<'_>, field: &str, value: String| {
                    p.ops.push(Op::Add {
                        ticket: id.clone(),
                        field: field.into(),
                        value,
                    })
                };
                for l in &req.labels {
                    add(p, "labels", l.clone());
                }
                for d in &deps {
                    add(p, "deps", d.to_string());
                }
                for l in &req.links {
                    add(p, "links", l.clone());
                }
                if let Some(f) = &from {
                    add(p, "links", format!("discovered_from:{f}"));
                }
                if let Some(d) = req.description.as_ref().filter(|d| !d.is_empty()) {
                    p.ops.push(Op::Desc {
                        ticket: id.clone(),
                        base: None,
                        text: d.clone(),
                    });
                }
                for b in &blocks {
                    p.ops.push(Op::Add {
                        ticket: b.clone(),
                        field: "deps".into(),
                        value: id.to_string(),
                    });
                }
                let mut lease = None;
                if claim {
                    let l = req.lease_s.unwrap_or(p.settings.lease_s);
                    check_lease(l)?;
                    p.ops.push(Op::Claim {
                        ticket: id.clone(),
                        lease_s: l,
                        takeover: false,
                    });
                    lease = Some(l);
                }
                check_values(p.actor, &p.ops)?;
                Ok((id, lease))
            })?;
            let (id, lease) = &c.out;
            let write =
                e.write_dto(&c, Some(id), vec!["created".into()], Vec::new(), Vec::new())?;
            Ok(CreateResult {
                write,
                ticket: e.ticket_now(id)?,
                claimed_lease_s: *lease,
            })
        })
    }

    /// Updates a ticket (mcp.md 5.7): fields, sets, the description, delete or restore, and
    /// conflict resolution, in one change.
    pub fn update(&mut self, req: &UpdateRequest) -> Result<UpdateResult> {
        if let Some(t) = &req.title {
            check_title(t)?;
        }
        if let Some(p) = req.priority {
            check_priority(p)?;
        }
        if let Some(t) = &req.ticket_type {
            check_name("type", t)?;
        }
        if let Some(s) = &req.status {
            check_name("status", s)?;
        }
        for k in req.fields.keys() {
            check_name("field", k)?;
            if KNOWN_FIELDS.contains(&k.as_str()) || KNOWN_SETS.contains(&k.as_str()) {
                return Err(Error::arg(format!(
                    "{k} is not an extra field; use its own parameter"
                )));
            }
        }
        if let Some(body) = &req.comment
            && (body.is_empty() || body.len() > 65_536)
        {
            return Err(Error::arg("a note body is 1 to 65,536 bytes"));
        }
        let nothing = req.title.is_none()
            && req.status.is_none()
            && req.priority.is_none()
            && req.assignee.is_none()
            && req.ticket_type.is_none()
            && req.deleted.is_none()
            && req.labels.is_empty()
            && req.deps.is_empty()
            && req.links.is_empty()
            && req.fields.is_empty()
            && req.description.is_none()
            && req.resolve.is_empty()
            && req.resolutions.is_empty()
            && req.comment.is_none()
            && !req.release_force;
        if nothing {
            return Err(Error::arg(
                "nothing to update: give at least one change or `resolve`",
            ));
        }
        if req.pick.is_some() && req.resolve.is_empty() {
            return Err(Error::arg("`pick` needs `resolve`"));
        }
        self.op(|e| {
            let mut stale_id = None;
            let r = e.commit(|p| {
                let id = p.resolve(&req.id)?;
                stale_id = Some(id.clone());
                let state = p.state(&id)?;
                p.check_guards(&id, &state, &req.guards)?;
                plan_update(p, &id, &state, req)
            });
            let c = match r {
                Ok(c) => c,
                Err(err) => return Err(e.attach_current(err, stale_id.as_ref())),
            };
            let out = &c.out;
            let resolved = out
                .resolutions
                .iter()
                .map(|r| ResolvedDto {
                    conflict: r.conflict.clone(),
                    choice: r.choice.clone(),
                    skipped: r.skipped,
                    effect: r.effect.clone(),
                })
                .collect();
            let write = e.write_dto(
                &c,
                Some(&out.id),
                out.items.clone(),
                out.unchanged.clone(),
                resolved,
            )?;
            let desc_head = if out.wrote_desc && c.change.is_some() {
                e.index
                    .get_ticket(&out.id)?
                    .and_then(|s| s.description.head)
                    .map(|h| h.to_string())
            } else {
                None
            };
            Ok(UpdateResult {
                write,
                ticket: Some(e.ticket_now(&out.id)?),
                desc_head,
            })
        })
    }

    /// Adds a note (mcp.md 5.8). `kind` defaults to `comment`; `handoff` and `revision` are
    /// refused.
    pub fn comment(&mut self, id: &str, body: &str, kind: Option<&str>) -> Result<UpdateResult> {
        let kind = kind.unwrap_or("comment").to_string();
        check_name("note kind", &kind)?;
        if kind == "handoff" {
            return Err(Error::arg("use handoff to write a handoff note"));
        }
        if kind == "revision" {
            return Err(Error::arg("note kind revision is reserved"));
        }
        if body.is_empty() || body.len() > 65_536 {
            return Err(Error::arg("a note body is 1 to 65,536 bytes"));
        }
        self.op(|e| {
            let c = e.commit(|p| {
                let tid = p.resolve(id)?;
                p.state(&tid)?;
                p.ops.push(Op::Note {
                    ticket: tid.clone(),
                    kind: kind.clone(),
                    body: body.to_string(),
                });
                p.auto_renew(&tid)?;
                Ok(tid)
            })?;
            let tid = c.out.clone();
            let item = format!("{kind} {}", note_excerpt(body, 80));
            let write = e.write_dto(&c, Some(&tid), vec![item], Vec::new(), Vec::new())?;
            Ok(UpdateResult {
                write,
                ticket: Some(e.ticket_now(&tid)?),
                desc_head: None,
            })
        })
    }

    /// Claims or renews (mcp.md 5.4), with the start rule.
    /// With `sync_before_claim`, syncs before and after (mcp.md 3.5; `sync_claim.rs`).
    pub fn claim(&mut self, req: &ClaimRequest) -> Result<ClaimResult> {
        if let Some(l) = req.lease_s {
            check_lease(l)?;
        }
        let mut sync = self.claim_sync_before()?;
        let mut r = self.claim_now(req)?;
        if let Some(cs) = sync.as_mut() {
            self.claim_sync_after(cs);
            r.local_until_sync = !cs.pushed;
        }
        r.sync = sync;
        Ok(r)
    }

    fn claim_now(&mut self, req: &ClaimRequest) -> Result<ClaimResult> {
        self.op(|e| {
            let mut tid = None;
            let r = e.commit(|p| {
                let id = p.resolve(&req.id)?;
                tid = Some(id.clone());
                let state = p.state(&id)?;
                p.check_guards(&id, &state, &req.guards)?;
                let plan = plan_claim(p, &id, req.lease_s, req.takeover, req.no_start)?;
                Ok((id, plan))
            });
            let c = match r {
                Ok(c) => c,
                Err(err) => return Err(e.attach_current(err, tid.as_ref())),
            };
            e.claim_result(&c)
        })
    }

    fn claim_result(&self, c: &Committed<(TicketId, ClaimPlan)>) -> Result<ClaimResult> {
        let (id, plan) = &c.out;
        let mut items = Vec::new();
        if let Some(s) = &plan.status {
            items.push(format!(
                "status {}->{}",
                s.from.as_deref().unwrap_or("null"),
                s.to.as_deref().unwrap_or("null")
            ));
        }
        items.push(match &plan.kind {
            ClaimKind::Claimed => "claimed".to_string(),
            ClaimKind::Renewed => "renewed".to_string(),
            ClaimKind::TookOver { from } => format!("took over from {from}"),
        });
        let write = self.write_dto(c, Some(id), items, Vec::new(), Vec::new())?;
        Ok(ClaimResult {
            write,
            ticket: self.ticket_now(id)?,
            claim: plan.kind.clone(),
            status: plan.status.clone(),
            lease_s: plan.lease_s,
            local_until_sync: self.remote().is_some(),
            sync: None,
        })
    }

    /// Releases (mcp.md 5.5), with the release rule.
    pub fn release(&mut self, req: &ReleaseRequest) -> Result<ReleaseResult> {
        if let Some(s) = &req.status {
            check_name("status", s)?;
        }
        self.op(|e| {
            let mut tid = None;
            let r = e.commit(|p| {
                let id = p.resolve(&req.id)?;
                tid = Some(id.clone());
                let state = p.state(&id)?;
                p.check_guards(&id, &state, &req.guards)?;
                let me = p.actor_id.clone();
                let human = !p.is_agent();
                let info = p.claim_info(&id)?;
                let force = match &info {
                    Some(c) if c.holder == me => false,
                    Some(c)
                        if req.force
                            && c.is_active(p.now_ms, p.lease_rule)
                            && (same_agent(&c.holder, &me) || human) =>
                    {
                        true
                    }
                    Some(c) if c.is_active(p.now_ms, p.lease_rule) => {
                        return Err(Error::new(
                            ErrorCode::NotHolder,
                            format!("{id} is held by {}, not by you", c.holder),
                        )
                        .with_hint(
                            if same_agent(&c.holder, &me) || human {
                                "release with force to release it anyway".to_string()
                            } else {
                                "only the holder, or the human, can release it".to_string()
                            },
                        ));
                    }
                    _ => {
                        return Err(Error::new(
                            ErrorCode::NotHolder,
                            format!("{id} is not claimed by you; nothing to release"),
                        ));
                    }
                };
                let status = release_status(p, &id, &state, req.status.as_deref())?;
                p.ops.push(Op::Release {
                    ticket: id.clone(),
                    force,
                });
                Ok((id, status))
            });
            let c = match r {
                Ok(c) => c,
                Err(err) => return Err(e.attach_current(err, tid.as_ref())),
            };
            let (id, status) = &c.out;
            let mut items = Vec::new();
            if status.changed() {
                items.push(format!(
                    "status {}->{}",
                    status.from.as_deref().unwrap_or("null"),
                    status.to.as_deref().unwrap_or("null")
                ));
            }
            items.push("released".into());
            let write = e.write_dto(&c, Some(id), items, Vec::new(), Vec::new())?;
            Ok(ReleaseResult {
                write,
                ticket: e.ticket_now(id)?,
                status: status.clone(),
            })
        })
    }

    /// Saves a handoff note (mcp.md 5.9), optionally releasing the claim.
    pub fn handoff(&mut self, req: &HandoffRequest) -> Result<HandoffResult> {
        if req.body.is_empty() || req.body.len() > 65_536 {
            return Err(Error::arg("a handoff note is 1 to 65,536 bytes"));
        }
        if let Some(s) = &req.status {
            check_name("status", s)?;
        }
        self.op(|e| {
            let mut tid = None;
            let r = e.commit(|p| {
                let id = p.resolve(&req.id)?;
                tid = Some(id.clone());
                let state = p.state(&id)?;
                p.check_guards(&id, &state, &req.guards)?;
                p.ops.push(Op::Note {
                    ticket: id.clone(),
                    kind: "handoff".into(),
                    body: req.body.clone(),
                });
                let me = p.actor_id.clone();
                let info = p.claim_info(&id)?;
                let mut released = None;
                let mut not_released = None;
                let mut status = None;
                if req.release {
                    match &info {
                        Some(c) if c.holder == me => {
                            released = Some(release_status(p, &id, &state, req.status.as_deref())?);
                            p.ops.push(Op::Release {
                                ticket: id.clone(),
                                force: false,
                            });
                        }
                        Some(c) if c.is_active(p.now_ms, p.lease_rule) => {
                            not_released = Some(Some(c.holder.clone()));
                        }
                        _ => not_released = Some(None),
                    }
                }
                if released.is_none()
                    && let Some(s) = &req.status
                {
                    p.check_status(s)?;
                    if state.status() != Some(s.as_str()) {
                        p.set(&id, "status", Value::String(s.clone()));
                    }
                    status = Some(StatusChange {
                        from: state.status().map(str::to_string),
                        to: Some(s.clone()),
                    });
                }
                if !req.release {
                    p.auto_renew(&id)?;
                }
                Ok((id, released, not_released, status))
            });
            let c = match r {
                Ok(c) => c,
                Err(err) => return Err(e.attach_current(err, tid.as_ref())),
            };
            let (id, released, not_released, status) = &c.out;
            let mut items = vec![format!("handoff {}", note_excerpt(&req.body, 80))];
            for s in [released, status].into_iter().flatten() {
                if s.changed() {
                    items.push(format!(
                        "status {}->{}",
                        s.from.as_deref().unwrap_or("null"),
                        s.to.as_deref().unwrap_or("null")
                    ));
                }
            }
            let write = e.write_dto(&c, Some(id), items, Vec::new(), Vec::new())?;
            Ok(HandoffResult {
                write,
                ticket: e.ticket_now(id)?,
                released: released.clone(),
                not_released: not_released.clone(),
                status: status.clone(),
            })
        })
    }

    /// `next` with `claim` (mcp.md 5.1): claims the first ready ticket, or the first stale one
    /// when none is ready, deciding under the write lock so two agents never get the same one.
    /// With `sync_before_claim`, syncs before and after (mcp.md 3.5; `sync_claim.rs`).
    pub fn next_claim(&mut self, req: &NextClaimRequest) -> Result<NextClaimResult> {
        if let Some(l) = req.lease_s {
            check_lease(l)?;
        }
        let mut sync = self.claim_sync_before()?;
        let mut r = self.next_claim_now(req)?;
        if let (Some(cs), Some(c)) = (sync.as_mut(), r.claim.as_mut()) {
            self.claim_sync_after(cs);
            c.local_until_sync = !cs.pushed;
            c.sync = sync;
        }
        Ok(r)
    }

    fn next_claim_now(&mut self, req: &NextClaimRequest) -> Result<NextClaimResult> {
        self.op(|e| {
            let replica = e.replica.clone();
            let c = e.commit(|p| {
                let ctx = ReadCtx::load(p.index, replica.clone(), p.now_ms, p.lease_rule)?;
                let me = p.actor_id.clone();
                let work = ctx.ready_work(&me, &req.query.labels, req.query.ticket_type.as_deref());
                let (ready, stale) = (work.ready, work.stale);
                let pick = ready.first().or(stale.first()).cloned();
                let Some(id) = pick else {
                    return Ok(None);
                };
                let more = ready.iter().filter(|t| **t != id).count();
                let plan = plan_claim(p, &id, req.lease_s, false, req.no_start)?;
                Ok(Some((id, plan, more)))
            })?;
            let holding = e.next(&NextQuery::default())?.holding;
            match c.out {
                None => {
                    let n = e.next(&req.query)?;
                    Ok(NextClaimResult {
                        claim: None,
                        ticket: None,
                        ready: 0,
                        why_none: n.why_none,
                        holding,
                    })
                }
                Some((id, plan, more)) => {
                    let c2 = Committed {
                        change: c.change.clone(),
                        hlc: c.hlc,
                        out: (id.clone(), plan),
                        new_conflicts: c.new_conflicts.clone(),
                    };
                    let claim = e.claim_result(&c2)?;
                    Ok(NextClaimResult {
                        claim: Some(claim),
                        ticket: Some(e.ticket_full_now(&id)?),
                        ready: more,
                        why_none: None,
                        holding,
                    })
                }
            }
        })
    }

    /// Asks the human (mcp.md 5.11).
    pub fn ask_human(&mut self, req: &AskRequest) -> Result<AskResult> {
        if req.question.is_empty() || req.question.len() > 4096 {
            return Err(Error::arg("a question is 1 to 4,096 bytes"));
        }
        if req.options.len() > 10
            || req
                .options
                .iter()
                .any(|o| !(1..=200).contains(&o.chars().count()))
        {
            return Err(Error::arg("at most 10 options of 1 to 200 characters each"));
        }
        if req.block && req.ticket.is_none() {
            return Err(Error::arg("`block` needs `ticket`"));
        }
        self.op(|e| {
            let c = e.commit(|p| {
                let ticket = req.ticket.as_deref().map(|t| p.resolve(t)).transpose()?;
                if let Some(t) = &ticket {
                    p.state(t)?;
                }
                p.ops.push(Op::Ask {
                    question: req.question.clone(),
                    options: req.options.clone(),
                    ticket: ticket.clone(),
                });
                let mut blocked = None;
                if req.block
                    && let Some(t) = &ticket
                {
                    let state = p.state(t)?;
                    let to = settings::first_of(&p.settings, Category::Blocked);
                    p.check_status(&to)?;
                    if state.status() != Some(to.as_str()) {
                        p.set(t, "status", Value::String(to.clone()));
                    }
                    blocked = Some(StatusChange {
                        from: state.status().map(str::to_string),
                        to: Some(to),
                    });
                }
                if let Some(t) = &ticket {
                    p.auto_renew(t)?;
                }
                Ok((ticket, blocked))
            })?;
            let (ticket, blocked) = &c.out;
            let ask_id = c
                .op_id(0)
                .ok_or_else(|| Error::internal("the ask was not written"))?;
            let ask = e.ask_now(&ask_id)?;
            let write = e.write_dto(
                &c,
                ticket.as_ref(),
                vec![format!("asked {}", short_ask_id(&ask_id))],
                Vec::new(),
                Vec::new(),
            )?;
            Ok(AskResult {
                write,
                ask,
                blocked: blocked.clone(),
            })
        })
    }

    /// Answers an ask (cli.md 6.16). Answering again is allowed: the last answer wins.
    pub fn answer(&mut self, req: &AnswerRequest) -> Result<AnswerResult> {
        self.op(|e| {
            let ask_id = ids::resolve_ask(&e.index, &req.ask)?;
            let ask = e.ask_now(&ask_id)?;
            let text = match (req.option, &req.text) {
                (Some(n), _) => ask.options.get(n.wrapping_sub(1)).cloned().ok_or_else(|| {
                    Error::arg(format!(
                        "{} has {} options; choose 1 to {}",
                        ask.short,
                        ask.options.len(),
                        ask.options.len()
                    ))
                })?,
                (None, Some(t)) if !t.is_empty() => t.clone(),
                _ => return Err(Error::arg("give the answer text or --option <n>")),
            };
            if text.len() > 4096 {
                return Err(Error::arg("an answer is 1 to 4,096 bytes"));
            }
            let previous = ask.answer.clone();
            if previous.is_some() {
                e.warn(
                    "answered",
                    Some(ask.short.clone()),
                    format!("{} already had an answer; the last answer wins", ask.short),
                );
            }
            let c = e.commit(|p| {
                p.ops.push(Op::Answer {
                    ask: ask_id.clone(),
                    text: text.clone(),
                });
                Ok(())
            })?;
            let write = e.write_dto(
                &c,
                None,
                vec![format!("answered {}", ask.short)],
                Vec::new(),
                Vec::new(),
            )?;
            Ok(AnswerResult {
                write,
                ask: e.ask_now(&ask_id)?,
                previous,
            })
        })
    }

    /// Sets a project setting (cli.md 6.22). Well-known keys are shape-checked and only a human
    /// may set them; `null` clears a key.
    pub fn config_set(&mut self, key: &str, value: Value) -> Result<UpdateResult> {
        if !matyan_core::ids::is_config_key(key) {
            return Err(Error::arg(format!(
                "{key:?} is not a config key (names joined by `.`)"
            )));
        }
        let well_known = settings::WELL_KNOWN_KEYS.contains(&key);
        if well_known {
            settings::check_value(key, &value).map_err(Error::arg)?;
            if self.actor.kind != ActorKind::Human {
                return Err(Error::new(
                    ErrorCode::HumanOnly,
                    format!("only a human may change the project setting {key}"),
                )
                .with_hint("ask_human"));
            }
        }
        self.op(|e| {
            let mut warnings = Vec::new();
            let c = e.commit(|p| {
                let current = p.project.config(key).cloned();
                if current.as_ref() == Some(&value) || (current.is_none() && value.is_null()) {
                    return Ok(false);
                }
                if well_known {
                    // The `config` check of `doctor` (cli.md 6.22), for the value written: the
                    // statuses `default_status` and `human_only` name must exist. A new
                    // `statuses` list is not refused for what it drops, so that the statuses can
                    // be renamed one key at a time (set `default_status` next); doctor reports
                    // the rest.
                    let after = settings::with_value(&p.settings, key, &value);
                    let problems = settings::status_problems(&after);
                    let own: Vec<&str> = problems
                        .iter()
                        .filter(|(k, _)| *k == key)
                        .map(|(_, m)| m.as_str())
                        .collect();
                    if !own.is_empty() {
                        return Err(Error::arg(format!(
                            "{}; statuses: {}",
                            own.join("; "),
                            settings::status_names(&after)
                        )));
                    }
                    let before = settings::status_problems(&p.settings);
                    let new: Vec<&str> = problems
                        .iter()
                        .filter(|x| !before.contains(x))
                        .map(|(_, m)| m.as_str())
                        .collect();
                    if !new.is_empty() {
                        warnings.push(format!(
                            "after this change {}; `matyan doctor` reports it",
                            new.join("; ")
                        ));
                    }
                }
                p.ops.push(Op::Config {
                    key: key.to_string(),
                    value: value.clone(),
                });
                check_values(p.actor, &p.ops)?;
                Ok(true)
            })?;
            for w in warnings {
                e.warn("config", None, w);
            }
            let items = if c.out {
                vec![format!("{key} set")]
            } else {
                Vec::new()
            };
            let unchanged = if c.out {
                Vec::new()
            } else {
                vec![key.to_string()]
            };
            let write = e.write_dto(&c, None, items, unchanged, Vec::new())?;
            Ok(UpdateResult {
                write,
                ticket: None,
                desc_head: None,
            })
        })
    }

    /// Resolves conflicts from the shell (cli.md 6.14): the conflicts are grouped by ticket, and
    /// each ticket's resolutions are one change. `set_value` gives a field conflict a new value
    /// (choice `edit`); `delete` deletes the ticket (choice `edit`).
    pub fn resolve_conflicts(
        &mut self,
        ids: &[String],
        choice: Choice,
        pick: Option<&str>,
        set_value: Option<Value>,
        delete: bool,
    ) -> Result<Vec<UpdateResult>> {
        self.op(|e| {
            let mut by_ticket: BTreeMap<TicketId, Vec<String>> = BTreeMap::new();
            let ctx = e.read_ctx()?;
            for id in ids {
                let id = id.trim();
                if let Some(c) = e.index.conflict(id)? {
                    by_ticket.entry(c.ticket).or_default().push(id.to_string());
                } else if ctx.cycles.iter().any(|c| c.id == id) {
                    return Err(Error::new(
                        ErrorCode::NotResolvable,
                        format!("{id} is a dependency cycle; it can't be resolved"),
                    )
                    .with_hint("remove a dependency (update --rm-dep) instead"));
                } else {
                    return Err(Error::not_found(format!("no conflict {id}")));
                }
            }
            let mut out = Vec::new();
            for (ticket, cfs) in by_ticket {
                let mut req = UpdateRequest {
                    id: ticket.to_string(),
                    resolve: cfs.clone(),
                    choice: Some(choice),
                    pick: pick.map(str::to_string),
                    ..UpdateRequest::default()
                };
                if delete {
                    req.deleted = Some(true);
                    req.choice = Some(Choice::Edit);
                }
                if let Some(v) = &set_value {
                    // An earlier ticket's write refreshes, and a change it picks up can give
                    // this conflict another candidate, and so another ID.
                    let conf = e
                        .index
                        .conflict(&cfs[0])?
                        .ok_or_else(|| Error::not_found(format!("no conflict {}", cfs[0])))?;
                    match (conf.kind, conf.field.as_deref()) {
                        (ConflictKind::Field, Some(f)) => set_known_field(&mut req, f, v.clone())?,
                        _ => {
                            return Err(Error::new(
                                ErrorCode::Choice,
                                format!(
                                    "{} is a {} conflict; --set applies to field conflicts",
                                    conf.id,
                                    conf.kind.as_str()
                                ),
                            ));
                        }
                    }
                    req.choice = Some(Choice::Edit);
                }
                out.push(e.update(&req)?);
            }
            Ok(out)
        })
    }
}

/// Puts a value for field `f` into an update request.
fn set_known_field(req: &mut UpdateRequest, f: &str, v: Value) -> Result<()> {
    let s = || {
        v.as_str()
            .map(str::to_string)
            .ok_or_else(|| Error::arg(format!("{f} takes a string")))
    };
    match f {
        "title" => req.title = Some(s()?),
        "status" => req.status = Some(s()?),
        "type" => req.ticket_type = Some(s()?),
        "priority" => {
            req.priority = Some(
                v.as_i64()
                    .ok_or_else(|| Error::arg("priority takes an integer 0 to 4"))?,
            )
        }
        "assignee" => req.assignee = Some(v.as_str().map(str::to_string)),
        "deleted" => {
            req.deleted = Some(
                v.as_bool()
                    .ok_or_else(|| Error::arg("deleted takes true or false"))?,
            )
        }
        other => {
            req.fields.insert(other.to_string(), v);
        }
    }
    Ok(())
}

/// What an update plan decided.
struct UpdateOut {
    id: TicketId,
    items: Vec<String>,
    unchanged: Vec<String>,
    resolutions: Vec<Resolution>,
    /// The plan has a `desc` op for the ticket.
    wrote_desc: bool,
}

/// A scalar `set`, unless the value is already current. `out` is (items, unchanged).
fn scalar(
    p: &mut Plan<'_>,
    id: &TicketId,
    state: &TicketState,
    out: &mut (Vec<String>, Vec<String>),
    field: &str,
    new: Value,
) {
    let cur = state.field(field).cloned().unwrap_or(Value::Null);
    if cur == new {
        out.1.push(field.to_string());
    } else {
        if field == "title" {
            out.0.push("title".to_string());
        } else {
            out.0.push(format!(
                "{field} {}->{}",
                item_value(Some(&cur)),
                item_value(Some(&new))
            ));
        }
        p.set(id, field, new);
    }
}

/// The ops of an update, under the lock.
fn plan_update(
    p: &mut Plan<'_>,
    id: &TicketId,
    state: &TicketState,
    req: &UpdateRequest,
) -> Result<UpdateOut> {
    // A deleted ticket accepts only a restore or resolutions (mcp.md 5.7). `deleted: true`
    // together with resolutions is `resolve --delete` (cli.md 6.14) on a ticket that is
    // deleted already, typically the result of a `delete` conflict: it writes no `set`.
    let resolves = !req.resolve.is_empty() || !req.resolutions.is_empty();
    if state.deleted() && req.deleted != Some(false) {
        let other = req.title.is_some()
            || req.status.is_some()
            || req.priority.is_some()
            || req.assignee.is_some()
            || req.ticket_type.is_some()
            || (req.deleted.is_some() && !resolves)
            || !req.labels.is_empty()
            || !req.deps.is_empty()
            || !req.links.is_empty()
            || !req.fields.is_empty()
            || req.description.is_some();
        if other {
            return Err(
                Error::new(ErrorCode::Deleted, format!("{id} is deleted")).with_hint(format!(
                    "update {{\"id\":\"{id}\",\"deleted\":false}} restores it"
                )),
            );
        }
    }

    let mut out = (Vec::new(), Vec::new());
    if let Some(t) = &req.title {
        scalar(p, id, state, &mut out, "title", Value::String(t.clone()));
    }
    if let Some(s) = &req.status {
        p.check_status(s)?;
        scalar(p, id, state, &mut out, "status", Value::String(s.clone()));
    }
    if let Some(pr) = req.priority {
        scalar(p, id, state, &mut out, "priority", Value::from(pr));
    }
    if let Some(a) = &req.assignee {
        let v = match a {
            Some(s) if !s.is_empty() => Value::String(s.clone()),
            _ => Value::Null,
        };
        scalar(p, id, state, &mut out, "assignee", v);
    }
    if let Some(t) = &req.ticket_type {
        scalar(p, id, state, &mut out, "type", Value::String(t.clone()));
    }
    for (k, v) in &req.fields {
        scalar(p, id, state, &mut out, k, v.clone());
    }
    let (mut items, mut unchanged) = out;
    if let Some(d) = req.deleted {
        let cur = state.deleted();
        if cur == d {
            unchanged.push("deleted".into());
        } else {
            items.push(format!("deleted {cur}->{d}"));
            p.set(id, "deleted", Value::Bool(d));
        }
    }

    // Sets.
    for (field, edits) in [
        ("labels", &req.labels),
        ("deps", &req.deps),
        ("links", &req.links),
    ] {
        let mut added = Vec::new();
        let mut removed = Vec::new();
        for edit in edits {
            match edit {
                SetEdit::Add(v) => {
                    let v = if field == "deps" {
                        let dep = p.resolve(v)?;
                        p.check_no_cycle(id, &dep, &[])?;
                        dep.to_string()
                    } else {
                        v.clone()
                    };
                    if state.set(field).any(|x| x == v) || added.contains(&v) {
                        unchanged.push(format!("{field} +{v}"));
                    } else {
                        p.ops.push(Op::Add {
                            ticket: id.clone(),
                            field: field.into(),
                            value: v.clone(),
                        });
                        added.push(v);
                    }
                }
                SetEdit::Remove(v) => {
                    let v = if field == "deps" {
                        p.resolve(v).map(|t| t.to_string()).unwrap_or(v.clone())
                    } else {
                        v.clone()
                    };
                    if !state.set(field).any(|x| x == v) {
                        unchanged.push(format!("{field} -{v}"));
                    } else if !removed.contains(&v) {
                        p.ops.push(Op::Remove {
                            ticket: id.clone(),
                            field: field.into(),
                            value: v.clone(),
                        });
                        removed.push(v);
                    }
                }
            }
        }
        let a: Vec<&str> = added.iter().map(String::as_str).collect();
        let r: Vec<&str> = removed.iter().map(String::as_str).collect();
        if let Some(i) = set_item(field, &a, &r) {
            items.push(i);
        }
    }

    // The description (mcp.md 3.6).
    let current = &state.description.text;
    let head = state.description.head.clone();
    if let Some(d) = &req.description {
        let (text, base, item) = match d {
            DescriptionEdit::Replace { text, base } => (
                text.clone(),
                base.clone().unwrap_or(head.clone()),
                "description".to_string(),
            ),
            DescriptionEdit::Append(t) => {
                let new = if current.is_empty() {
                    t.clone()
                } else {
                    format!("{}\n\n{t}", current.trim_end_matches('\n'))
                };
                (new, head.clone(), "description appended".to_string())
            }
            DescriptionEdit::Edits(edits) => {
                let mut text = current.clone();
                for (i, ed) in edits.iter().enumerate() {
                    let n = text.matches(&ed.old).count();
                    if n != 1 || ed.old.is_empty() {
                        return Err(Error::new(
                            ErrorCode::NoMatch,
                            format!(
                                "description edit {}: {:?} occurs {n} times; it must occur \
                                 exactly once",
                                i + 1,
                                ed.old
                            ),
                        )
                        .with_hint("get the ticket again"));
                    }
                    text = text.replacen(&ed.old, &ed.new, 1);
                }
                let n = edits.len();
                (
                    text,
                    head.clone(),
                    format!("description {n} edit{}", if n == 1 { "" } else { "s" }),
                )
            }
        };
        if &text == current && base == head {
            unchanged.push("description".into());
        } else {
            p.ops.push(Op::Desc {
                ticket: id.clone(),
                base,
                text,
            });
            items.push(item);
        }
    }

    // Conflict resolution (mcp.md 3.7): `resolve` with the call's `choice` and `pick`, then
    // the per-conflict `resolutions`, all in this change.
    let changes_anything = !p.ops.is_empty();
    let mut fields: BTreeSet<String> = [
        ("title", req.title.is_some()),
        ("status", req.status.is_some()),
        ("priority", req.priority.is_some()),
        ("assignee", req.assignee.is_some()),
        ("type", req.ticket_type.is_some()),
        ("deleted", req.deleted.is_some()),
    ]
    .into_iter()
    .filter(|(_, given)| *given)
    .map(|(f, _)| f.to_string())
    .collect();
    fields.extend(req.fields.keys().cloned());
    let call = CallEdits {
        changes_anything,
        fields,
        desc: req.description.is_some(),
        deleted: req.deleted,
    };
    let wanted: Vec<(String, Option<Choice>, Option<String>)> = req
        .resolve
        .iter()
        .map(|cf| (cf.trim().to_string(), req.choice, req.pick.clone()))
        .chain(
            req.resolutions
                .iter()
                .map(|r| (r.conflict.trim().to_string(), r.choice, r.pick.clone())),
        )
        .collect();
    let mut resolutions = Vec::new();
    let mut resolve_ops = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for (cf, choice, pick) in &wanted {
        let cf = cf.as_str();
        if seen.iter().any(|s| s == cf) {
            return Err(Error::arg(format!("{cf} is resolved twice in one update")));
        }
        seen.push(cf.to_string());
        let conf = match state.conflicts.iter().find(|c| c.id == cf) {
            Some(c) => c.clone(),
            None => {
                if p.index.conflict(cf)?.is_some() {
                    return Err(Error::arg(format!("{cf} is a conflict on another ticket")));
                }
                // A cycle?
                let ctx = ReadCtx::load(p.index, Some(p.replica.clone()), p.now_ms, p.lease_rule)?;
                if ctx.cycles.iter().any(|c| c.id == cf) {
                    return Err(Error::new(
                        ErrorCode::NotResolvable,
                        format!("{cf} is a dependency cycle; it can't be resolved"),
                    )
                    .with_hint(format!(
                        "remove a dependency instead: update {{\"id\":\"{id}\",\"deps\":[\"-<id>\"]}}"
                    )));
                }
                return Err(Error::not_found(format!("no conflict {cf} on {id}")));
            }
        };
        if let Some(by) = &conf.resolved_by {
            let actor = p
                .index
                .get_change(&by.change)?
                .map(|r| r.change.actor.id())
                .unwrap_or_default();
            resolutions.push(Resolution {
                conflict: cf.to_string(),
                choice: choice.map(|c| c.as_str()).unwrap_or("keep").into(),
                skipped: true,
                effect: format!("{cf} already resolved by {actor}"),
            });
            continue;
        }
        let ch = choice.unwrap_or(if pick.is_some() {
            Choice::Ours
        } else if changes_anything {
            Choice::Edit
        } else {
            Choice::Keep
        });
        let r = resolve_one(p, id, state, pick.as_deref(), &conf, ch, &call)?;
        resolve_ops.push(Op::Resolve {
            ticket: id.clone(),
            conflict: cf.to_string(),
            choice: r.0.clone(),
            pick: r.1.clone(),
        });
        resolutions.push(Resolution {
            conflict: cf.to_string(),
            choice: r.0,
            skipped: false,
            effect: r.2,
        });
    }
    p.ops.extend(resolve_ops);

    // A comment in the same change.
    if let Some(body) = &req.comment {
        p.ops.push(Op::Note {
            ticket: id.clone(),
            kind: "comment".into(),
            body: body.clone(),
        });
        items.push(format!("comment {}", note_excerpt(body, 80)));
    }

    // A forced release in the same change (mcp.md 3.4: an agent may release only its own
    // sessions' claims; the human anyone's).
    if req.release_force {
        match p.claim_info(id)? {
            Some(c) => {
                let me = p.actor_id.clone();
                let mine = c.holder == me;
                if !mine && p.is_agent() && !same_agent(&c.holder, &me) {
                    return Err(Error::new(
                        ErrorCode::NotHolder,
                        format!("{id} is held by {}, not by you", c.holder),
                    )
                    .with_hint("only the holder, or the human, can release it"));
                }
                // A requested status counts even when it is current and wrote no op.
                let sets_status = req.status.is_some()
                    || p.ops.iter().any(
                        |o| matches!(o, Op::Set { ticket, field, .. } if ticket == id && field == "status"),
                    );
                if !sets_status {
                    let s = release_status(p, id, state, None)?;
                    if s.changed() {
                        items.push(format!(
                            "status {}->{}",
                            s.from.as_deref().unwrap_or("null"),
                            s.to.as_deref().unwrap_or("null")
                        ));
                    }
                }
                p.ops.push(Op::Release {
                    ticket: id.clone(),
                    force: !mine,
                });
                items.push(if mine {
                    "released".to_string()
                } else {
                    format!("released the claim of {}", c.holder)
                });
            }
            None => unchanged.push("claim".into()),
        }
    }
    if !p.ops.is_empty() && !req.release_force {
        p.auto_renew(id)?;
    }
    check_values(p.actor, &p.ops)?;
    // A description written by the call or by a resolution that takes a candidate's version.
    let wrote_desc = p.ops.iter().any(|o| matches!(o, Op::Desc { .. }));
    Ok(UpdateOut {
        id: id.clone(),
        items,
        unchanged,
        resolutions,
        wrote_desc,
    })
}

/// What an update call itself asks for besides its resolutions: what choice `edit` needs, and
/// what a candidate choice must not also set (mcp.md 3.7). A requested value that is already
/// current writes no op but still counts as set.
struct CallEdits {
    /// The plan wrote an op before the resolutions.
    changes_anything: bool,
    /// The fields the call sets, `deleted` included.
    fields: BTreeSet<String>,
    /// The call changes the description.
    desc: bool,
    /// The call's `deleted`: `Some(true)` deletes the ticket, even one that is deleted already.
    deleted: Option<bool>,
}

/// One resolution: (recorded choice, pick, effect text). Adds the ops that set the chosen state.
fn resolve_one(
    p: &mut Plan<'_>,
    id: &TicketId,
    state: &TicketState,
    pick: Option<&str>,
    conf: &Conflict,
    choice: Choice,
    call: &CallEdits,
) -> Result<(String, Option<OpId>, String)> {
    let field_desc = |v: Option<&Value>| item_value(v);
    // The candidate for ours, theirs or pick.
    let mut ours_flags = Vec::new();
    for c in &conf.candidates {
        let replica = p.index.change_file(&c.op.change)?.map(|f| f.replica);
        ours_flags.push(replica.as_ref() == Some(p.replica));
    }
    let candidate = |choice: Choice| -> Result<usize> {
        if let Some(label) = pick {
            return (0..conf.candidates.len())
                .find(|i| crate::read::label(*i) == label)
                .ok_or_else(|| {
                    Error::new(
                        ErrorCode::Choice,
                        format!(
                            "{} has candidates a to {}; no {label}",
                            conf.id,
                            crate::read::label(conf.candidates.len().saturating_sub(1))
                        ),
                    )
                });
        }
        let want = choice == Choice::Ours;
        let matching: Vec<usize> = (0..conf.candidates.len())
            .filter(|i| ours_flags[*i] == want)
            .collect();
        if matching.len() == 1 {
            Ok(matching[0])
        } else {
            Err(Error::new(
                ErrorCode::Choice,
                format!(
                    "{} has {} candidates that are {}; choose with pick (a, b, ...) or keep",
                    conf.id,
                    matching.len(),
                    choice.as_str()
                ),
            )
            .with_hint("pick"))
        }
    };
    let picks = pick.is_some() || matches!(choice, Choice::Ours | Choice::Theirs);
    match conf.kind {
        ConflictKind::Claim if picks || choice == Choice::Edit => {
            return Err(Error::new(
                ErrorCode::Choice,
                format!(
                    "{}: a claim can't be written on another actor's behalf; choices: keep, \
                     dismiss",
                    conf.id
                ),
            ));
        }
        ConflictKind::Create if picks => {
            return Err(Error::new(
                ErrorCode::Choice,
                format!(
                    "{}: splitting a collided ID is not supported in v1; choices: keep, \
                     dismiss, edit (or create a new ticket linked split_from:{id})",
                    conf.id
                ),
            ));
        }
        _ => {}
    }
    if !picks {
        return match choice {
            Choice::Keep | Choice::Dismiss => {
                let effect = match (conf.kind, conf.field.as_deref()) {
                    (ConflictKind::Field, Some(f)) => {
                        format!("{f} stays {}", field_desc(state.field(f)))
                    }
                    (ConflictKind::Desc, _) => "description stays merged".into(),
                    (ConflictKind::Delete, _) => {
                        if state.deleted() {
                            "stays deleted".into()
                        } else {
                            "stays restored".into()
                        }
                    }
                    (ConflictKind::Claim, _) => "claim stays".into(),
                    _ => "kept as is".into(),
                };
                Ok((choice.as_str().into(), None, effect))
            }
            Choice::Edit => {
                // Deleting the ticket settles any conflict on it (cli.md 6.14 `--delete`), also
                // when it is deleted already.
                let deletes = call.deleted == Some(true)
                    || p.ops.iter().any(|o| {
                        matches!(o, Op::Set { field, value, .. }
                            if field == "deleted" && value == &Value::Bool(true))
                    });
                let ok = deletes
                    || match (conf.kind, conf.field.as_deref()) {
                        (ConflictKind::Field, Some(f)) => {
                            call.fields.contains(f)
                                || p.ops
                                    .iter()
                                    .any(|o| matches!(o, Op::Set { field, .. } if field == f))
                        }
                        (ConflictKind::Desc, _) => {
                            call.desc || p.ops.iter().any(|o| matches!(o, Op::Desc { .. }))
                        }
                        (ConflictKind::Delete, _) => {
                            call.deleted.is_some() || call.changes_anything
                        }
                        _ => call.changes_anything,
                    };
                if !ok {
                    return Err(Error::arg(format!(
                        "choice edit for {} needs the same call to {}",
                        conf.id,
                        match (conf.kind, conf.field.as_deref()) {
                            (ConflictKind::Field, Some(f)) => format!("set {f}"),
                            (ConflictKind::Desc, _) => "change the description".into(),
                            (ConflictKind::Delete, _) => "set deleted or change a field".into(),
                            _ => "change a field".into(),
                        }
                    )));
                }
                Ok(("edit".into(), None, "edited".into()))
            }
            _ => unreachable!("ours and theirs pick"),
        };
    }
    let i = candidate(choice)?;
    let x = &conf.candidates[i];
    let recorded = if ours_flags[i] { "ours" } else { "theirs" };
    let label = crate::read::label(i);
    let effect = match conf.kind {
        ConflictKind::Field => {
            let f = conf.field.clone().unwrap_or_default();
            // A requested value counts even when it is current and wrote no op.
            let sets_field = call.fields.contains(&f)
                || p.ops
                    .iter()
                    .any(|o| matches!(o, Op::Set { field, .. } if *field == f));
            if sets_field {
                return Err(Error::arg(format!(
                    "choice {} for {} takes a candidate's {f}; don't also set {f} in the same call",
                    choice.as_str(),
                    conf.id
                )));
            }
            let v = x.value.clone().unwrap_or(Value::Null);
            let cur = state.field(&f).cloned().unwrap_or(Value::Null);
            if f == "status"
                && let Some(s) = v.as_str()
            {
                p.check_status(s)?;
            }
            if cur == v {
                format!("{f} stays {}", field_desc(Some(&v)))
            } else {
                p.set(id, &f, v.clone());
                format!("{f} {}->{}", field_desc(Some(&cur)), field_desc(Some(&v)))
            }
        }
        ConflictKind::Desc => {
            if call.desc {
                return Err(Error::arg(format!(
                    "choice {} for {} takes a candidate's description; don't also change the \
                     description in the same call",
                    choice.as_str(),
                    conf.id
                )));
            }
            let changes = p.index.changes_for_ticket(id)?;
            let text = fold::version_text(&changes, id, x.op.change.as_str()).unwrap_or_default();
            if text == state.description.text {
                format!("description stays as {label}'s")
            } else {
                p.ops.push(Op::Desc {
                    ticket: id.clone(),
                    base: state.description.head.clone(),
                    text,
                });
                format!("description set to {label}'s version")
            }
        }
        ConflictKind::Delete => {
            let is_delete = conf.result.as_ref() == Some(&x.op);
            // The call sets `deleted` itself (the TUI's `D` stages a delete next to the other
            // rows' choices): a candidate that agrees writes nothing more; one that contradicts
            // it would leave two `set deleted` ops in one change.
            if let Some(d) = call.deleted {
                if d != is_delete {
                    return Err(Error::arg(format!(
                        "choice {} for {} {} the ticket, but the same call sets deleted {d}",
                        choice.as_str(),
                        conf.id,
                        if is_delete { "deletes" } else { "restores" },
                    )));
                }
                let effect = match (d, state.deleted()) {
                    (true, true) => "stays deleted",
                    (true, false) => "deleted",
                    (false, true) => "restored",
                    (false, false) => "stays restored",
                };
                return Ok((recorded.into(), Some(x.op.clone()), effect.into()));
            }
            if is_delete {
                if state.deleted() {
                    "stays deleted".into()
                } else {
                    p.set(id, "deleted", Value::Bool(true));
                    "deleted".into()
                }
            } else if state.deleted() {
                p.set(id, "deleted", Value::Bool(false));
                "restored".into()
            } else {
                "stays restored".into()
            }
        }
        _ => "kept as is".into(),
    };
    Ok((recorded.into(), Some(x.op.clone()), effect))
}
