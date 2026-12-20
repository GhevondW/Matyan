//! The state dump (normative: `docs/spec/testvectors/README.md`).
//!
//! A JSON value made from a folded state; two states are equal when their dumps have the same
//! canonical JSON. HLCs are in text form, actors are actor IDs and ops are op IDs. Test
//! harnesses compare it with the `expect` of the fold vectors.

use serde_json::{Map, Value, json};

use crate::canonical;
use crate::query::{Cycle, Inbox};
use crate::state::{Ask, Conflict, ConflictKind, ProjectState, State, TicketState};

/// The dump of a whole state: `{"tickets", "config", "asks"}`. Only tickets that exist (8.1).
pub fn dump_state(state: &State) -> Value {
    let tickets: Map<String, Value> = state
        .tickets
        .iter()
        .filter(|(_, t)| t.exists)
        .map(|(id, t)| (id.to_string(), dump_ticket(t)))
        .collect();
    let mut out = dump_project(&state.project);
    out.as_object_mut()
        .expect("an object")
        .insert("tickets".into(), Value::Object(tickets));
    out
}

/// The dump as canonical JSON text, for byte comparison.
///
/// The dump nests a change's values deeper than the change did (a field value by two levels,
/// a conflict candidate's by four), so a valid change near the nesting limit of 4.1 gives a
/// dump past it: the dump is written by the canonical rules without that limit.
pub fn dump_text(state: &State) -> String {
    let bytes = canonical::to_canonical_unbounded(&dump_state(state))
        .expect("a dump holds only values of valid changes");
    String::from_utf8(bytes).expect("canonical JSON is UTF-8")
}

/// The project part of the dump: `{"config", "asks"}`.
pub fn dump_project(project: &ProjectState) -> Value {
    let config: Map<String, Value> = project
        .config
        .iter()
        .map(|(k, f)| (k.clone(), json!({"value": f.value, "op": f.op.to_string()})))
        .collect();
    let asks: Map<String, Value> = project
        .asks
        .iter()
        .map(|(id, a)| (id.to_string(), dump_ask(a)))
        .collect();
    json!({"config": config, "asks": asks})
}

/// The dump of one ticket that exists.
pub fn dump_ticket(t: &TicketState) -> Value {
    let created = t.created.as_ref().map_or(
        Value::Null,
        |c| json!({"hlc": c.hlc.to_string(), "actor": c.actor, "op": c.op.to_string()}),
    );
    let fields: Map<String, Value> = t
        .fields
        .iter()
        .map(|(f, v)| (f.clone(), json!({"value": v.value, "op": v.op.to_string()})))
        .collect();
    let sets: Map<String, Value> = t
        .sets
        .iter()
        .filter(|(_, es)| !es.is_empty())
        .map(|(f, es)| (f.clone(), json!(es)))
        .collect();
    let notes: Vec<Value> = t
        .notes
        .iter()
        .map(|n| {
            json!({"id": n.id, "hlc": n.hlc.to_string(), "actor": n.actor, "kind": n.kind,
                   "body": n.body})
        })
        .collect();
    let holder = t.claim.as_ref().map_or(Value::Null, |c| {
        json!({"actor": c.holder, "op": c.op.to_string(), "since": c.since.to_string(),
               "last_change": c.last_change.to_string(), "expires_ms": c.expires_ms})
    });
    let lost: Vec<Value> = t
        .lost_claims
        .iter()
        .map(|l| json!({"op": l.op.to_string(), "actor": l.actor}))
        .collect();
    let mut conflicts: Vec<&Conflict> = t.conflicts.iter().collect();
    conflicts.sort_by(|a, b| a.id.cmp(&b.id));
    json!({
        "created": created,
        "updated": t.updated.map(|h| h.to_string()),
        "fields": fields,
        "sets": sets,
        "notes": notes,
        "desc": {"text": t.description.text,
                 "head": t.description.head.as_ref().map(|h| h.to_string())},
        "claim": {"holder": holder, "lost": lost},
        "conflicts": conflicts.into_iter().map(dump_conflict).collect::<Vec<_>>(),
    })
}

/// The dump of one conflict.
pub fn dump_conflict(c: &Conflict) -> Value {
    let field_kind = c.kind == ConflictKind::Field;
    let candidates: Vec<Value> = c
        .candidates
        .iter()
        .map(|cand| {
            let mut v = json!({"op": cand.op.to_string(), "hlc": cand.hlc.to_string(),
                               "actor": cand.actor});
            if field_kind {
                v["value"] = cand.value.clone().unwrap_or(Value::Null);
            }
            v
        })
        .collect();
    let mut out = json!({
        "id": c.id,
        "kind": c.kind.as_str(),
        "candidates": candidates,
        "result": c.result.as_ref().map(|o| o.to_string()),
        "resolved_by": c.resolved_by.as_ref().map(|o| o.to_string()),
    });
    if field_kind {
        out["field"] = json!(c.field);
    }
    out
}

/// The dump of one ask and its answer.
pub fn dump_ask(a: &Ask) -> Value {
    json!({
        "question": a.question,
        "options": a.options,
        "ticket": a.ticket.as_ref().map(|t| t.to_string()),
        "actor": a.actor,
        "hlc": a.hlc.to_string(),
        "answer": a.answer.as_ref().map(|ans| json!({
            "op": ans.op.to_string(), "text": ans.text, "actor": ans.actor,
            "hlc": ans.hlc.to_string(),
        })),
    })
}

/// The `inbox` query result in the shape of the query vectors.
pub fn dump_inbox(inbox: &Inbox) -> Value {
    json!({
        "asks": inbox.asks.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
        "conflicts": inbox.conflicts,
        "review": inbox.review.iter().map(|t| t.to_string()).collect::<Vec<_>>(),
    })
}

/// The `cycles` query result in the shape of the query vectors.
pub fn dump_cycles(cycles: &[Cycle]) -> Value {
    Value::Array(
        cycles
            .iter()
            .map(|c| {
                json!({"id": c.id,
                       "members": c.members.iter().map(|m| m.to_string()).collect::<Vec<_>>()})
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Actor, ActorKind, Change, Op};
    use std::collections::BTreeMap;

    #[test]
    fn a_field_value_at_the_nesting_limit_dumps() {
        // ops (2) > op (3) > value: 61 arrays reach depth 64, the limit of a change file.
        let mut value = json!(1);
        for _ in 0..61 {
            value = json!([value]);
        }
        let ticket: crate::TicketId = "mt-7f3k9".parse().unwrap();
        let change = Change {
            v: 1,
            hlc: "2026-12-20T00:01:12.004Z/0".parse().unwrap(),
            replica: "k3m9x2q7pa".parse().unwrap(),
            actor: Actor {
                kind: ActorKind::Human,
                name: "ghevond".into(),
                machine: "laptop".into(),
                model: None,
                session: None,
                extra: BTreeMap::new(),
            },
            seen: BTreeMap::new(),
            ops: vec![
                Op::Create {
                    ticket: ticket.clone(),
                },
                Op::Set {
                    ticket,
                    field: "estimate".into(),
                    value,
                },
            ],
            extra: BTreeMap::new(),
        };
        let (_, _, record) = crate::validate::encode_valid(&change).unwrap();
        let text = dump_text(&crate::fold::fold(&[record]));
        assert!(text.contains(&format!("{}1{}", "[".repeat(61), "]".repeat(61))));
    }
}
