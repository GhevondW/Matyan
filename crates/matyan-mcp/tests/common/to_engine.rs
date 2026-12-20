//! The example fixtures of `example_project.rs` as the engine's typed results, so the spec's
//! examples can be rendered through `matyan_engine::compact` (the text the CLI's `--compact`
//! and the MCP server share).

#![allow(dead_code)]

use std::collections::BTreeMap;

use matyan_core::Hlc;
use matyan_core::query::Category;
use matyan_engine::dto::{
    AnswerDto, AskDto, CandidateDto, ClaimDto, ConflictDto, NoteDto, ResolvedByDto, ResolvedDto,
    StampDto, TicketFull, WriteDto,
};
use matyan_engine::ops::{
    AskResult, ClaimKind as EClaimKind, ClaimResult, CreateResult, HandoffResult, NextClaimResult,
    ReleaseResult, StatusChange, UpdateResult,
};
use matyan_engine::read::{HeldTicket, NextResult, ResumeResult, SearchResult};
use matyan_engine::{Error, ErrorCode};

use super::example_project as ex;
use super::view::*;

/// The short ask ID: `q-` and 8 hex characters, then `.<index>` if the op index is not 0.
pub fn short_ask(op_id: &str) -> String {
    let (change, index) = op_id.split_once('/').expect("an op ID");
    if index == "0" {
        format!("q-{}", &change[..8])
    } else {
        format!("q-{}.{index}", &change[..8])
    }
}

fn item_value(v: Option<&serde_json::Value>) -> String {
    match v {
        None | Some(serde_json::Value::Null) => "null".into(),
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// An item as the engine writes it (`status a->b`, `labels +m1`, `comment "..."`).
pub fn change_item(i: &ChangeItem) -> String {
    match i {
        ChangeItem::Field { name, old, new } => {
            format!(
                "{name} {}->{}",
                item_value(old.as_ref()),
                item_value(new.as_ref())
            )
        }
        ChangeItem::Title => "title".into(),
        ChangeItem::Description(DescChange::Replaced) => "description".into(),
        ChangeItem::Description(DescChange::Edits(n)) => {
            format!("description {n} edit{}", if *n == 1 { "" } else { "s" })
        }
        ChangeItem::Set {
            name,
            added,
            removed,
        } => {
            let parts: Vec<String> = added
                .iter()
                .map(|a| format!("+{a}"))
                .chain(removed.iter().map(|r| format!("-{r}")))
                .collect();
            format!("{name} {}", parts.join(" "))
        }
        ChangeItem::Note { kind, body } => {
            let first: String = body.chars().take(80).collect();
            format!("{kind} {}", serde_json::Value::String(first))
        }
    }
}

pub fn hlc(ms: u64) -> String {
    Hlc::new(ms, 0).to_string()
}

fn category(status: &str) -> Category {
    match status {
        "in_progress" => Category::Active,
        "blocked" => Category::Blocked,
        "review" => Category::Review,
        "done" => Category::Done,
        "cancelled" => Category::Cancelled,
        _ => Category::Todo,
    }
}

pub fn write(ticket: &str) -> WriteDto {
    WriteDto {
        change: Some("0".repeat(32)),
        ticket: Some(ticket.to_string()),
        items: vec![],
        resolved: vec![],
        new_conflicts: vec![],
        rev: None,
        unchanged: vec![],
    }
}

pub fn ticket(t: &Ticket, now: u64) -> matyan_engine::dto::Ticket {
    let claim = t.lease.map(|l| {
        let (active, expires_ms) = match l {
            Lease::Left(s) => (true, now + s * 1000),
            Lease::Expired => (false, now.saturating_sub(1)),
        };
        ClaimDto {
            actor: t.held_by.clone().unwrap_or_default(),
            since: t.rev.clone(),
            expires: String::new(),
            active,
            expires_ms,
        }
    });
    matyan_engine::dto::Ticket {
        id: t.id.clone(),
        title: t.title.clone(),
        status: Some(t.status.clone()),
        category: category(&t.status),
        priority: t.priority,
        ticket_type: t.ticket_type.clone(),
        assignee: t.assignee.clone(),
        labels: t.labels.clone(),
        deps: t.deps.iter().map(|d| d.id.clone()).collect(),
        waiting_on: t.waiting.clone(),
        dep_status: t
            .deps
            .iter()
            .map(|d| (d.id.clone(), d.status.clone()))
            .collect(),
        links: t.links.clone(),
        fields: t.fields.iter().cloned().collect::<BTreeMap<_, _>>(),
        sets: BTreeMap::new(),
        deleted: t.deleted,
        claim: match (claim, &t.held_by) {
            (Some(c), _) => Some(c),
            (None, Some(h)) => Some(ClaimDto {
                actor: h.clone(),
                since: t.rev.clone(),
                expires: String::new(),
                active: true,
                expires_ms: now + 1_800_000,
            }),
            (None, None) => None,
        },
        open_conflicts: t.conflicts as u32,
        open_asks: t.asks as u32,
        rev: Some(t.rev.clone()),
        created: None,
        updated: Some(StampDto {
            hlc: t.rev.clone(),
            actor: t.by.clone(),
        }),
    }
}

pub fn note(n: &Note) -> NoteDto {
    NoteDto {
        id: String::new(),
        kind: n.kind.clone(),
        actor: n.actor.clone(),
        hlc: hlc(n.time_ms),
        body: n.body.clone(),
    }
}

pub fn conflict(c: &Conflict) -> ConflictDto {
    let label = |i: usize| ((b'a' + i as u8) as char).to_string();
    let candidates: Vec<CandidateDto> = c
        .candidates
        .iter()
        .enumerate()
        .map(|(i, cand)| CandidateDto {
            label: label(i),
            op: format!("{:032x}/{i}", i + 1),
            hlc: hlc(cand.time_ms),
            actor: cand.actor.clone(),
            replica: None,
            ours: cand.ours,
            value: cand.value.clone(),
        })
        .collect();
    let (kind, field, members) = match &c.kind {
        ConflictKind::Field { field } => ("field", Some(field.clone()), None),
        ConflictKind::Desc => ("desc", None, None),
        ConflictKind::Delete { .. } => ("delete", None, None),
        ConflictKind::Claim => ("claim", None, None),
        ConflictKind::Create => ("create", None, None),
        ConflictKind::Cycle { path } => ("cycle", None, Some(path.clone())),
    };
    let result = match &c.kind {
        ConflictKind::Delete { .. } => c
            .candidates
            .iter()
            .position(|x| x.deletes)
            .map(|i| candidates[i].op.clone()),
        _ => c.standing.map(|i| candidates[i].op.clone()),
    };
    ConflictDto {
        id: c.id.clone(),
        kind: kind.into(),
        ticket: c.ticket.clone(),
        field,
        members,
        candidates,
        result,
        resolved: c.is_resolved(),
        resolved_by: c.resolved_by.as_ref().map(|a| ResolvedByDto {
            op: "x".into(),
            actor: a.clone(),
            choice: Some("keep".into()),
        }),
        now: None,
        detail: None,
    }
}

/// A conflict as `get` reads it, with its detail.
pub fn conflict_with(c: &Conflict, detail: matyan_engine::ConflictDetail) -> ConflictDto {
    ConflictDto {
        detail: Some(Box::new(detail)),
        ..conflict(c)
    }
}

pub fn ask(a: &Ask) -> AskDto {
    AskDto {
        id: a.id.clone(),
        short: short_ask(&a.id),
        question: a.question.clone(),
        options: a.options.clone(),
        ticket: a.ticket.clone(),
        actor: a.actor.clone(),
        hlc: hlc(a.time_ms),
        answer: a.answer.as_ref().map(|x| AnswerDto {
            text: x.text.clone(),
            actor: x.actor.clone(),
            hlc: hlc(x.time_ms),
            op: "y".into(),
        }),
    }
}

pub fn detail(d: &TicketDetail, now: u64) -> TicketFull {
    TicketFull {
        ticket: ticket(&d.ticket, now),
        description: d.description.clone(),
        desc_head: d.desc_head.clone(),
        notes: d.notes.iter().map(note).collect(),
        conflicts: d.conflicts.iter().map(conflict).collect(),
        asks: d.asks.iter().map(ask).collect(),
    }
}

fn status(s: &(String, String)) -> StatusChange {
    StatusChange {
        from: Some(s.0.clone()),
        to: Some(s.1.clone()),
    }
}

fn outcome(s: &StatusOutcome) -> StatusChange {
    match s {
        StatusOutcome::Changed { old, new } => StatusChange {
            from: Some(old.clone()),
            to: Some(new.clone()),
        },
        StatusOutcome::Stays(s) => StatusChange {
            from: Some(s.clone()),
            to: Some(s.clone()),
        },
    }
}

fn bare(id: &str, now: u64) -> matyan_engine::dto::Ticket {
    ticket(
        &Ticket {
            id: id.into(),
            ..Default::default()
        },
        now,
    )
}

pub fn claim(c: &ClaimOut, now: u64) -> ClaimResult {
    ClaimResult {
        write: write(&c.ticket),
        ticket: bare(&c.ticket, now),
        claim: match &c.kind {
            ClaimKind::Claimed => EClaimKind::Claimed,
            ClaimKind::Renewed => EClaimKind::Renewed,
            ClaimKind::TookOver { from } => EClaimKind::TookOver { from: from.clone() },
        },
        status: c.status.as_ref().map(status),
        lease_s: c.lease_s as u32,
        local_until_sync: c.local_until_sync,
        sync: None,
    }
}

pub fn next(r: &NextOut, now: u64) -> NextResult {
    NextResult {
        tickets: r
            .tickets
            .iter()
            .filter(|t| !t.stale)
            .map(|t| ticket(t, now))
            .collect(),
        ready: r.ready,
        stale: r
            .tickets
            .iter()
            .filter(|t| t.stale)
            .map(|t| ticket(t, now))
            .collect(),
        holding: r.you_hold.clone(),
        why_none: None,
    }
}

pub fn next_claim(r: &NextOut, now: u64) -> NextClaimResult {
    let c = r.claimed.as_ref().expect("claimed");
    NextClaimResult {
        claim: Some(claim(&c.claim, now)),
        ticket: Some(detail(&c.detail, now)),
        ready: c.more_ready,
        why_none: None,
        holding: r.you_hold.clone(),
    }
}

pub fn search(r: &SearchOut, now: u64) -> SearchResult {
    SearchResult {
        tickets: r.tickets.iter().map(|t| ticket(t, now)).collect(),
        total: r.total,
        snippets: BTreeMap::new(),
    }
}

pub fn release(r: &ReleaseOut, now: u64) -> ReleaseResult {
    ReleaseResult {
        write: write(&r.ticket),
        ticket: bare(&r.ticket, now),
        status: outcome(&r.status),
    }
}

pub fn create(r: &CreateOut, now: u64) -> CreateResult {
    CreateResult {
        write: write(&r.ticket.id),
        ticket: ticket(&r.ticket, now),
        claimed_lease_s: r.claimed_lease_s.map(|l| l as u32),
    }
}

pub fn update(r: &UpdateOut) -> UpdateResult {
    let mut w = write(&r.ticket);
    w.items = r.items.iter().map(change_item).collect();
    w.unchanged = r.unchanged.clone();
    w.resolved = r
        .resolutions
        .iter()
        .map(|x| ResolvedDto {
            conflict: x.conflict.clone(),
            choice: x.choice.clone(),
            skipped: x.skipped,
            effect: x.effect.clone(),
        })
        .collect();
    w.new_conflicts = r.new_conflicts.iter().map(conflict).collect();
    UpdateResult {
        write: w,
        ticket: None,
        desc_head: None,
    }
}

pub fn handoff(r: &HandoffOut, now: u64) -> HandoffResult {
    HandoffResult {
        write: write(&r.ticket),
        ticket: bare(&r.ticket, now),
        released: match &r.release {
            Some(HandoffRelease::Released(s)) => Some(outcome(s)),
            _ => None,
        },
        not_released: match &r.release {
            Some(HandoffRelease::NotHolder { holder }) => Some(holder.clone()),
            _ => None,
        },
        status: r.status.as_ref().map(status),
    }
}

pub fn resume(r: &ResumeOut, actor: &str, model: Option<&str>, now: u64) -> ResumeResult {
    ResumeResult {
        actor: actor.into(),
        model: model.map(str::to_string),
        project: r.project.clone(),
        prefix: r.prefix.clone(),
        trusted: r.trusted,
        held: r
            .held
            .iter()
            .map(|h| {
                let (state, by, released) = match &h.claim {
                    ClaimState::Held { by, .. } => ("held", Some(by.clone()), None),
                    ClaimState::Expired { .. } => ("expired", None, None),
                    ClaimState::Released { at_ms } => ("released", None, Some(hlc(*at_ms))),
                };
                let mut t = ticket(&h.detail.ticket, now);
                if let (ClaimState::Held { left_s, .. }, Some(c)) = (&h.claim, t.claim.as_mut()) {
                    c.expires_ms = now + left_s * 1000;
                }
                HeldTicket {
                    full: None,
                    ticket: t,
                    claim_state: state.into(),
                    claim_actor: by,
                    claimed: None,
                    expires: None,
                    released,
                    handoff: h
                        .detail
                        .notes
                        .iter()
                        .rev()
                        .find(|n| n.kind == "handoff")
                        .map(note),
                }
            })
            .collect(),
        asks: r.asks.iter().map(ask).collect(),
        conflicts: r.conflicts.iter().map(conflict).collect(),
        context: r.context.clone(),
        other_sessions: r
            .held
            .iter()
            .filter_map(|h| {
                let holder = h.detail.ticket.held_by.as_ref()?;
                (holder != actor && holder.starts_with("laptop/claude-code#"))
                    .then(|| (h.detail.ticket.id.clone(), holder.clone()))
            })
            .collect(),
    }
}

pub fn ask_result(r: &AskOut) -> AskResult {
    AskResult {
        write: write(r.ticket.as_deref().unwrap_or("")),
        ask: AskDto {
            id: r.id.clone(),
            short: short_ask(&r.id),
            question: String::new(),
            options: vec![],
            ticket: r.ticket.clone(),
            actor: ex::ME.into(),
            hlc: String::new(),
            answer: None,
        },
        blocked: r.status.as_ref().map(status),
    }
}

pub fn error(e: &ErrorOut, now: u64) -> Error {
    let code = match e.code {
        "E_CLAIMED" => ErrorCode::Claimed,
        "E_STALE" => ErrorCode::Stale,
        "E_NOT_FOUND" => ErrorCode::NotFound,
        _ => ErrorCode::Arg,
    };
    let mut err = Error::new(code, e.message.clone());
    err.hint = e.hint.clone();
    err.current = e.current.as_ref().map(|d| Box::new(detail(d, now)));
    err
}

pub fn notice(n: &Notice) -> matyan_engine::Notice {
    match n {
        Notice::Changed { ticket, by, items } => matyan_engine::Notice {
            kind: "changed".into(),
            subject: Some(ticket.clone()),
            message: String::new(),
            actor: Some(by.clone()),
            reason: None,
            at: None,
            items: items.iter().map(change_item).collect(),
            conflict: None,
            ask: None,
        },
        Notice::Answered {
            ask: id,
            ticket,
            by,
            answer,
        } => matyan_engine::Notice {
            kind: "answered".into(),
            subject: Some(short_ask(id)),
            message: String::new(),
            actor: Some(by.clone()),
            reason: None,
            at: None,
            items: vec![],
            conflict: None,
            ask: Some(AskDto {
                id: id.clone(),
                short: short_ask(id),
                question: String::new(),
                options: vec![],
                ticket: ticket.clone(),
                actor: ex::ME.into(),
                hlc: String::new(),
                answer: Some(AnswerDto {
                    text: answer.clone(),
                    actor: by.clone(),
                    hlc: String::new(),
                    op: String::new(),
                }),
            }),
        },
        Notice::ClaimLost { ticket, by, how } => matyan_engine::Notice {
            kind: "claim_lost".into(),
            subject: Some(ticket.clone()),
            message: String::new(),
            actor: Some(by.clone()),
            reason: Some(
                match how {
                    LostHow::EarlierClaim => "earlier_claim",
                    LostHow::TookOver => "takeover",
                    LostHow::Released => "released",
                }
                .into(),
            ),
            at: None,
            items: vec![],
            conflict: None,
            ask: None,
        },
        Notice::Conflict(c) => matyan_engine::Notice {
            kind: "conflict".into(),
            subject: Some(c.id.clone()),
            message: String::new(),
            actor: None,
            reason: None,
            at: None,
            items: vec![],
            conflict: Some(conflict(c)),
            ask: None,
        },
        Notice::Line { .. } => panic!("a whole line is not an engine notice"),
    }
}

/// A sync report: committed and pushed, received changes on tickets, new conflicts.
pub fn sync_report(
    committed: usize,
    received: usize,
    tickets: usize,
    new_conflicts: Vec<ConflictDto>,
) -> matyan_engine::SyncReport {
    matyan_engine::SyncReport {
        mode: "branch".into(),
        committed,
        pushed: committed,
        push: Some("fast_forward".into()),
        push_requested: true,
        received,
        received_tickets: (0..tickets).map(|i| format!("mt-t{i:04}")).collect(),
        new_conflicts,
        remote: Some("origin".into()),
        branch: Some("matyan-data".into()),
        attempts: 1,
        ..Default::default()
    }
}
