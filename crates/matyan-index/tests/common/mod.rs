//! Shared helpers for the index tests: building valid changes, a naive stand-in fold, and
//! hand-built states.
#![allow(dead_code)]

use std::collections::BTreeMap;

use matyan_core::state::{Candidate, Description, Stamp};
use matyan_core::validate::encode_valid;
use matyan_core::{
    Actor, ActorKind, Ask, Change, ChangeId, ChangeRecord, Claim, Conflict, ConflictKind,
    FieldValue, Hlc, Note, Op, OpId, ProjectState, ReplicaId, TicketId, TicketState,
};
use matyan_index::{Index, IngestItem};
use serde_json::{Value, json};
use tempfile::TempDir;

/// 2026-12-20T00:00:00.000Z.
pub const T0: u64 = 1_797_724_800_000;

pub fn rid(s: &str) -> ReplicaId {
    ReplicaId::parse(s).unwrap()
}

pub fn tid(s: &str) -> TicketId {
    TicketId::parse(s).unwrap()
}

pub fn hlc(offset_ms: u64, counter: u32) -> Hlc {
    Hlc::new(T0 + offset_ms, counter)
}

pub fn actor(machine: &str, name: &str) -> Actor {
    Actor {
        kind: ActorKind::Agent,
        name: name.into(),
        machine: machine.into(),
        model: None,
        session: None,
        extra: BTreeMap::new(),
    }
}

/// A valid change by `<replica>/agent`, encoded with `encode_valid`.
pub fn change(replica: &str, at: Hlc, seen: &[(&str, Hlc)], ops: Vec<Op>) -> ChangeRecord {
    change_by(actor(replica, "agent"), replica, at, seen, ops)
}

pub fn change_by(
    actor: Actor,
    replica: &str,
    at: Hlc,
    seen: &[(&str, Hlc)],
    ops: Vec<Op>,
) -> ChangeRecord {
    let change = Change {
        v: 1,
        hlc: at,
        replica: rid(replica),
        actor,
        seen: seen.iter().map(|(r, h)| (rid(r), *h)).collect(),
        ops,
        extra: BTreeMap::new(),
    };
    encode_valid(&change).unwrap().2
}

pub fn items(records: &[ChangeRecord]) -> Vec<IngestItem> {
    records.iter().cloned().map(IngestItem::new).collect()
}

pub fn create(t: &str) -> Op {
    Op::Create { ticket: tid(t) }
}

pub fn set(t: &str, field: &str, value: Value) -> Op {
    Op::Set {
        ticket: tid(t),
        field: field.into(),
        value,
    }
}

pub fn add(t: &str, field: &str, value: &str) -> Op {
    Op::Add {
        ticket: tid(t),
        field: field.into(),
        value: value.into(),
    }
}

pub fn note(t: &str, kind: &str, body: &str) -> Op {
    Op::Note {
        ticket: tid(t),
        kind: kind.into(),
        body: body.into(),
    }
}

pub fn claim(t: &str, lease_s: u32) -> Op {
    Op::Claim {
        ticket: tid(t),
        lease_s,
        takeover: false,
    }
}

pub fn ask(question: &str, ticket: Option<&str>) -> Op {
    Op::Ask {
        question: question.into(),
        options: vec![],
        ticket: ticket.map(tid),
    }
}

pub fn config(key: &str, value: Value) -> Op {
    Op::Config {
        key: key.into(),
        value,
    }
}

/// A new, built index in a temporary state dir.
pub fn open_temp() -> (TempDir, Index) {
    let dir = tempfile::tempdir().unwrap();
    let index = Index::open_in_state_dir(dir.path(), 1).unwrap();
    assert!(index.ensure_ready().unwrap());
    (dir, index)
}

/// A naive stand-in for the real fold: applies the ticket's ops in the order given (the index's
/// total order), last writer wins, with no conflict detection.
pub fn mini_fold(id: &TicketId, changes: &[ChangeRecord]) -> TicketState {
    let mut s = TicketState::new(id.clone());
    for rec in changes {
        let at = rec.change.hlc;
        let who = rec.change.actor.id();
        for (i, op) in rec.change.ops.iter().enumerate() {
            if op.ticket() != Some(id) {
                continue;
            }
            let op_id = OpId::new(rec.id.clone(), i as u32);
            s.updated = Some(at);
            match op {
                Op::Create { .. } => {
                    if !s.exists {
                        s.exists = true;
                        s.created = Some(Stamp {
                            op: op_id,
                            hlc: at,
                            actor: who.clone(),
                        });
                    }
                }
                Op::Set { field, value, .. } => {
                    s.fields.insert(
                        field.clone(),
                        FieldValue {
                            value: value.clone(),
                            op: op_id,
                            hlc: at,
                            actor: who.clone(),
                        },
                    );
                }
                Op::Add { field, value, .. } => {
                    s.sets
                        .entry(field.clone())
                        .or_default()
                        .insert(value.clone());
                }
                Op::Remove { field, value, .. } => {
                    if let Some(set) = s.sets.get_mut(field) {
                        set.remove(value);
                        if set.is_empty() {
                            s.sets.remove(field);
                        }
                    }
                }
                Op::Desc { text, .. } => {
                    s.description = Description {
                        text: text.clone(),
                        head: Some(rec.id.clone()),
                    };
                }
                Op::Note { kind, body, .. } => s.notes.push(Note {
                    id: op_id.to_string(),
                    hlc: at,
                    actor: who.clone(),
                    kind: kind.clone(),
                    body: body.clone(),
                }),
                Op::Claim { lease_s, .. } => {
                    s.claim = Some(Claim {
                        holder: who.clone(),
                        op: op_id,
                        since: at,
                        last_change: rec.id.clone(),
                        expires_ms: at.wall_ms + 1000 * u64::from(*lease_s),
                    })
                }
                Op::Release { .. } => s.claim = None,
                _ => {}
            }
        }
    }
    s
}

/// A naive project fold: config last writer wins, asks and their last answer.
pub fn mini_project_fold(changes: &[ChangeRecord]) -> ProjectState {
    let mut p = ProjectState::default();
    for rec in changes {
        for (i, op) in rec.change.ops.iter().enumerate() {
            let op_id = OpId::new(rec.id.clone(), i as u32);
            match op {
                Op::Config { key, value } => {
                    p.config.insert(
                        key.clone(),
                        FieldValue {
                            value: value.clone(),
                            op: op_id,
                            hlc: rec.change.hlc,
                            actor: rec.change.actor.id(),
                        },
                    );
                }
                Op::Ask {
                    question,
                    options,
                    ticket,
                } => {
                    p.asks.insert(
                        op_id.clone(),
                        Ask {
                            id: op_id,
                            hlc: rec.change.hlc,
                            replica: Some(rec.change.replica.clone()),
                            actor: rec.change.actor.id(),
                            question: question.clone(),
                            options: options.clone(),
                            ticket: ticket.clone(),
                            answer: None,
                        },
                    );
                }
                Op::Answer { ask, text } => {
                    if let Some(a) = p.asks.get_mut(ask) {
                        a.answer = Some(matyan_core::state::Answer {
                            op: op_id,
                            hlc: rec.change.hlc,
                            actor: rec.change.actor.id(),
                            text: text.clone(),
                        });
                    }
                }
                _ => {}
            }
        }
    }
    p
}

/// A fake op ID: change `n` repeated (as hex), index `i`.
pub fn op_id(n: u8, i: u32) -> OpId {
    let hex = format!("{:x}", n % 16).repeat(32);
    OpId::new(ChangeId::parse(&hex).unwrap(), i)
}

pub fn fake_change_id(n: u8) -> ChangeId {
    ChangeId::parse(&format!("{:x}", n % 16).repeat(32)).unwrap()
}

fn fv(value: Value, at: Hlc) -> FieldValue {
    FieldValue {
        value,
        op: op_id(1, 0),
        hlc: at,
        actor: "laptop/alice".into(),
    }
}

/// A hand-built, existing ticket created at `hlc(created_ms, 0)`.
pub fn ticket(id: &str, title: &str, status: &str, priority: i64, created_ms: u64) -> TicketState {
    let at = hlc(created_ms, 0);
    let mut s = TicketState::new(tid(id));
    s.exists = true;
    s.created = Some(Stamp {
        op: op_id(1, 0),
        hlc: at,
        actor: "laptop/alice".into(),
    });
    s.updated = Some(at);
    s.fields.insert("title".into(), fv(json!(title), at));
    s.fields.insert("status".into(), fv(json!(status), at));
    s.fields.insert("priority".into(), fv(json!(priority), at));
    s
}

pub fn with_field(mut s: TicketState, name: &str, value: Value) -> TicketState {
    let at = s.updated.unwrap_or(hlc(0, 0));
    s.fields.insert(name.into(), fv(value, at));
    s
}

pub fn with_set(mut s: TicketState, field: &str, values: &[&str]) -> TicketState {
    s.sets
        .entry(field.into())
        .or_default()
        .extend(values.iter().map(|v| v.to_string()));
    s
}

pub fn with_claim(mut s: TicketState, holder: &str, expires_ms: u64) -> TicketState {
    s.claim = Some(Claim {
        holder: holder.into(),
        op: op_id(2, 0),
        since: hlc(0, 0),
        last_change: fake_change_id(2),
        expires_ms,
    });
    s
}

pub fn conflict(id: &str, ticket: &str, kind: ConflictKind, resolved: bool) -> Conflict {
    Conflict {
        id: id.into(),
        kind,
        ticket: tid(ticket),
        field: (kind == ConflictKind::Field).then(|| "title".to_string()),
        candidates: vec![
            Candidate {
                op: op_id(3, 0),
                hlc: hlc(1, 0),
                actor: "a/x".into(),
                value: (kind == ConflictKind::Field).then(|| json!("one")),
            },
            Candidate {
                op: op_id(4, 0),
                hlc: hlc(2, 0),
                actor: "b/y".into(),
                value: (kind == ConflictKind::Field).then_some(Value::Null),
            },
        ],
        result: Some(op_id(4, 0)),
        resolved_by: resolved.then(|| op_id(5, 0)),
    }
}
