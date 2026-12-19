//! A naive fold of one ticket: a line-by-line port of the reference implementation
//! (`tools/refimpl/matyan_ref/fold.py`), on whole change records and the definitions of
//! `matyan_core::causality`, with the full merge3 (no shortcuts) and the version text of 8.5
//! recomputed from scratch. Slow on purpose: the property tests compare the real fold with it.

use std::collections::{BTreeMap, HashMap};

use matyan_core::causality::{concurrent, observed, saw};
use matyan_core::fold::conflict_id;
use matyan_core::merge3::merge3_full;
use matyan_core::{ChangeRecord, Op, TicketId};
use serde_json::{Map, Value, json};

struct NOp<'a> {
    rec: &'a ChangeRecord,
    idx: usize,
    op: &'a Op,
}

impl NOp<'_> {
    fn id(&self) -> String {
        format!("{}/{}", self.rec.id, self.idx)
    }
    fn actor(&self) -> String {
        self.rec.change.actor.id()
    }
    fn hlc(&self) -> String {
        self.rec.change.hlc.to_string()
    }
}

struct Cf {
    kind: &'static str,
    field: Option<String>,
    cands: Vec<usize>,
    result: usize,
    resolved_by: Option<usize>,
}

struct Holder {
    op: usize,
    last_change: usize, // op index whose rec is the last change
    expires_ms: u64,
    since: String,
}

/// The dump of the ticket (as in `matyan_core::dump::dump_ticket`), or `None` if it doesn't
/// exist.
pub fn fold_ticket_dump(id: &TicketId, changes: &[ChangeRecord]) -> Option<Value> {
    let mut recs: Vec<&ChangeRecord> = changes
        .iter()
        .filter(|r| r.change.ops.iter().any(|o| o.ticket() == Some(id)))
        .collect();
    recs.sort_by(|a, b| a.order_key().cmp(&b.order_key()));
    recs.dedup_by(|a, b| a.id == b.id);
    let ops: Vec<NOp> = recs
        .iter()
        .flat_map(|r| {
            r.change
                .ops
                .iter()
                .enumerate()
                .filter(|(_, o)| o.ticket() == Some(id))
                .map(move |(idx, op)| NOp { rec: r, idx, op })
        })
        .collect();
    let desc_ops: Vec<usize> = (0..ops.len())
        .filter(|&i| matches!(ops[i].op, Op::Desc { .. }))
        .collect();
    let desc_by_change: HashMap<&str, usize> = desc_ops
        .iter()
        .map(|&i| (ops[i].rec.id.as_str(), i))
        .collect();
    let mut memo: HashMap<usize, String> = HashMap::new();

    let mut created: Option<usize> = None;
    let mut fields: BTreeMap<String, usize> = BTreeMap::new();
    let mut notes: Vec<Value> = Vec::new();
    let mut text = String::new();
    let mut head: Option<usize> = None;
    let mut holder: Option<Holder> = None;
    let mut lost: Vec<usize> = Vec::new();
    let mut cfs: Vec<Cf> = Vec::new();

    for (p, o) in ops.iter().enumerate() {
        match o.op {
            Op::Create { .. } => {
                created.get_or_insert(p);
            }
            Op::Set { field, value, .. } => {
                if let Some(&x) = fields.get(field) {
                    let xv = set_value(ops[x].op);
                    if ops[x].rec.id != o.rec.id
                        && canon(xv) != canon(value)
                        && concurrent(ops[x].rec, o.rec)
                    {
                        cfs.push(cf("field", Some(field.clone()), vec![x, p], p));
                    }
                }
                fields.insert(field.clone(), p);
            }
            Op::Note { kind, body, .. } => notes.push(json!({
                "id": o.id(), "hlc": o.hlc(), "actor": o.actor(), "kind": kind, "body": body,
            })),
            Op::Desc { text: theirs, .. } => {
                let base = base_text(&ops, &desc_ops, &desc_by_change, &mut memo, p);
                let (result, overlap) = merge3_full(&base, &text, theirs);
                if overlap {
                    let h = head.expect("an overlap needs a previous description");
                    cfs.push(cf("desc", None, vec![h, p], p));
                    notes.push(json!({
                        "id": format!("rev:{}", o.rec.id), "hlc": o.hlc(),
                        "actor": ops[h].actor(), "kind": "revision", "body": text,
                    }));
                }
                head = Some(p);
                text = result;
            }
            Op::Claim {
                lease_s, takeover, ..
            } => {
                let exp = o.rec.change.hlc.wall_ms + 1000 * u64::from(*lease_s);
                let fresh = Holder {
                    op: p,
                    last_change: p,
                    expires_ms: exp,
                    since: o.hlc(),
                };
                match &mut holder {
                    None => holder = Some(fresh),
                    Some(h) if ops[h.op].actor() == o.actor() => {
                        h.expires_ms = exp;
                        h.last_change = p;
                    }
                    Some(h) if o.rec.change.hlc.wall_ms >= h.expires_ms => holder = Some(fresh),
                    Some(h) if *takeover && saw(o.rec, ops[h.last_change].rec) => {
                        holder = Some(fresh)
                    }
                    Some(h) => {
                        lost.push(p);
                        if !saw(o.rec, ops[h.last_change].rec) {
                            cfs.push(cf("claim", None, vec![h.op, p], h.op));
                        }
                    }
                }
            }
            Op::Release { force, .. } => {
                // Released by the holder (step 2), or forced by an informed writer (step 3).
                if let Some(h) = &holder
                    && (ops[h.op].actor() == o.actor()
                        || (*force && saw(o.rec, ops[h.last_change].rec)))
                {
                    holder = None;
                }
            }
            _ => {}
        }
    }
    let created = created?;

    // 8.3: add wins.
    let mut adds: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    let mut removes: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    for (p, o) in ops.iter().enumerate() {
        match o.op {
            Op::Add { field, value, .. } => adds
                .entry((field.clone(), value.clone()))
                .or_default()
                .push(p),
            Op::Remove { field, value, .. } => removes
                .entry((field.clone(), value.clone()))
                .or_default()
                .push(p),
            _ => {}
        }
    }
    let mut sets: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for ((field, e), xs) in &adds {
        let rs = removes
            .get(&(field.clone(), e.clone()))
            .cloned()
            .unwrap_or_default();
        let alive = xs.iter().any(|&x| {
            !rs.iter()
                .any(|&r| observed(ops[r].rec, ops[r].idx, ops[x].rec, ops[x].idx))
        });
        if alive {
            sets.entry(field.clone()).or_default().push(e.clone());
        }
    }

    // 8.7: delete conflicts.
    let is_set_deleted = |o: &NOp| matches!(o.op, Op::Set { field, .. } if field == "deleted");
    for (d, od) in ops.iter().enumerate() {
        if !(is_set_deleted(od) && set_value(od.op) == &Value::Bool(true)) {
            continue;
        }
        let mut first: BTreeMap<&str, usize> = BTreeMap::new();
        for (p, o) in ops.iter().enumerate() {
            if o.rec.id == od.rec.id || is_set_deleted(o) {
                continue;
            }
            first.entry(o.rec.id.as_str()).or_insert(p);
        }
        let mut others: Vec<usize> = first
            .values()
            .copied()
            .filter(|&p| concurrent(ops[p].rec, od.rec))
            .collect();
        if !others.is_empty() {
            others.push(d);
            others.sort_unstable();
            cfs.push(cf("delete", None, others, d));
        }
    }
    // 8.7: create conflict.
    let creates: Vec<usize> = (0..ops.len())
        .filter(|&p| matches!(ops[p].op, Op::Create { .. }))
        .collect();
    'outer: for (i, &a) in creates.iter().enumerate() {
        for &b in &creates[i + 1..] {
            if concurrent(ops[a].rec, ops[b].rec) {
                cfs.push(cf("create", None, creates.clone(), creates[0]));
                break 'outer;
            }
        }
    }

    // Dedupe by ID, then resolve.
    let mut seen_ids: BTreeMap<String, usize> = BTreeMap::new();
    let mut unique: Vec<(String, Cf)> = Vec::new();
    for c in cfs {
        let cand_ids: Vec<String> = c.cands.iter().map(|&p| ops[p].id()).collect();
        let cid = conflict_id(c.kind, id.as_str(), c.field.as_deref(), &cand_ids);
        if seen_ids.insert(cid.clone(), unique.len()).is_none() {
            unique.push((cid, c));
        }
    }
    for (cid, c) in &mut unique {
        c.resolved_by = (0..ops.len())
            .find(|&p| matches!(ops[p].op, Op::Resolve { conflict, .. } if conflict == cid));
        if c.resolved_by.is_some() {
            continue;
        }
        let loser = ops[*c.cands.last().unwrap()].actor();
        c.resolved_by = (0..ops.len()).find(|&p| {
            let o = &ops[p];
            let kind_ok = match c.kind {
                "field" => {
                    matches!(o.op, Op::Set { field, .. } if Some(field) == c.field.as_ref())
                }
                "desc" => matches!(o.op, Op::Desc { .. }),
                "delete" => is_set_deleted(o),
                "claim" => o.actor() == loser,
                _ => false,
            };
            kind_ok && c.cands.iter().all(|&q| saw(o.rec, ops[q].rec))
        });
    }
    unique.sort_by(|a, b| a.0.cmp(&b.0));

    let conflicts: Vec<Value> = unique
        .iter()
        .map(|(cid, c)| {
            let cands: Vec<Value> = c
                .cands
                .iter()
                .map(|&p| {
                    let mut v = json!({"op": ops[p].id(), "hlc": ops[p].hlc(),
                                       "actor": ops[p].actor()});
                    if c.kind == "field" {
                        v["value"] = set_value(ops[p].op).clone();
                    }
                    v
                })
                .collect();
            let mut v = json!({"id": cid, "kind": c.kind, "candidates": cands,
                               "result": ops[c.result].id(),
                               "resolved_by": c.resolved_by.map(|p| ops[p].id())});
            if c.kind == "field" {
                v["field"] = json!(c.field);
            }
            v
        })
        .collect();
    let mut field_map = Map::new();
    for (f, &p) in &fields {
        field_map.insert(
            f.clone(),
            json!({"value": set_value(ops[p].op), "op": ops[p].id()}),
        );
    }
    let mut sets_map = Map::new();
    for (f, mut es) in sets {
        es.sort();
        sets_map.insert(f, json!(es));
    }
    let holder = holder.map_or(Value::Null, |h| {
        json!({"actor": ops[h.op].actor(), "op": ops[h.op].id(), "since": h.since,
               "last_change": ops[h.last_change].rec.id.to_string(),
               "expires_ms": h.expires_ms})
    });
    Some(json!({
        "created": {"hlc": ops[created].hlc(), "actor": ops[created].actor(),
                    "op": ops[created].id()},
        "updated": ops.last().unwrap().hlc(),
        "fields": field_map,
        "sets": sets_map,
        "notes": notes,
        "desc": {"text": text, "head": head.map(|p| ops[p].rec.id.to_string())},
        "claim": {"holder": holder,
                  "lost": lost.iter().map(|&p| json!({"op": ops[p].id(),
                                                      "actor": ops[p].actor()}))
                              .collect::<Vec<_>>()},
        "conflicts": conflicts,
    }))
}

fn cf(kind: &'static str, field: Option<String>, cands: Vec<usize>, result: usize) -> Cf {
    Cf {
        kind,
        field,
        cands,
        result,
        resolved_by: None,
    }
}

fn set_value(op: &Op) -> &Value {
    match op {
        Op::Set { value, .. } => value,
        _ => unreachable!(),
    }
}

fn canon(v: &Value) -> String {
    matyan_core::canonical::to_canonical_string(v).unwrap()
}

/// 8.5: the version text of the change of desc op `b`: the fold of the desc ops its change
/// saw, plus `b`, in total order.
fn version_text(
    ops: &[NOp],
    desc_ops: &[usize],
    by_change: &HashMap<&str, usize>,
    memo: &mut HashMap<usize, String>,
    b: usize,
) -> String {
    if let Some(t) = memo.get(&b) {
        return t.clone();
    }
    let mut text = String::new();
    for &d in desc_ops {
        if d == b || saw(ops[b].rec, ops[d].rec) {
            let base = base_text(ops, desc_ops, by_change, memo, d);
            let Op::Desc { text: t, .. } = ops[d].op else {
                unreachable!()
            };
            text = merge3_full(&base, &text, t).0;
        }
        if d == b {
            break;
        }
    }
    memo.insert(b, text.clone());
    text
}

fn base_text(
    ops: &[NOp],
    desc_ops: &[usize],
    by_change: &HashMap<&str, usize>,
    memo: &mut HashMap<usize, String>,
    d: usize,
) -> String {
    let Op::Desc { base, .. } = ops[d].op else {
        unreachable!()
    };
    let Some(base) = base else {
        return String::new();
    };
    match by_change.get(base.as_str()) {
        Some(&bop) if saw(ops[d].rec, ops[bop].rec) => {
            version_text(ops, desc_ops, by_change, memo, bop)
        }
        _ => String::new(),
    }
}
