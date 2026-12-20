//! The fold (format.md section 8): the state of a set of valid changes.
//!
//! The result depends only on the set: the fold sorts the changes into the total order of
//! section 6 (and ignores duplicates) and applies ops in that order. Tickets are independent:
//! [`fold_ticket`] sees only the ops that name one ticket and [`fold_project`] only project ops,
//! which lets an index refold one ticket at a time.
//!
//! Inside a ticket the fold works on an indexed copy of the changes that touch it: replicas are
//! numbered, `seen` vectors become sorted vectors of `(replica, HLC)`, so `saw` is one binary
//! search. Add-wins sets use a per-replica frontier of the removes instead of comparing every
//! add with every remove. Implicit resolutions only look at ops of the right kind after the
//! last candidate (a change that saw another sorts after it). Description version texts (8.5)
//! are computed once per `desc` change, in total order, each starting from a fold that is
//! already known (an earlier version, or the main fold's text) for the longest prefix of its
//! causal past that allows it; a writer that had synced everything costs one merge per edit,
//! and merge3 answers the trivial cases without matching lines. The result is exactly that of
//! the definitions: `tests/properties.rs` compares it with a naive port of the reference.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::Value;

use crate::canonical;
use crate::hlc::Hlc;
use crate::ids::{OpId, TicketId};
use crate::merge3::merge3;
use crate::model::{ChangeRecord, Op};
use crate::state::{
    Answer, Ask, Candidate, Claim, Conflict, ConflictKind, Description, FieldValue, LostClaim,
    Note, ProjectState, Stamp, State, TicketState,
};

// ------------------------------------------------------------------ the API

/// The state of a set of changes: every ticket that an op names, and the project state.
pub fn fold(changes: &[ChangeRecord]) -> State {
    fold_refs(&changes.iter().collect::<Vec<_>>())
}

/// [`fold`] over borrowed records.
pub fn fold_refs(changes: &[&ChangeRecord]) -> State {
    let mut by_ticket: BTreeMap<&TicketId, Vec<&ChangeRecord>> = BTreeMap::new();
    for &rec in changes {
        for ticket in tickets_of(rec) {
            by_ticket.entry(ticket).or_default().push(rec);
        }
    }
    let tickets = by_ticket
        .into_iter()
        .map(|(id, recs)| (id.clone(), fold_ticket_refs(id, &recs)))
        .collect();
    State {
        tickets,
        project: fold_project_refs(changes),
    }
}

/// The state of one ticket: a pure function of the ops that name it. `changes` may come in any
/// order, may hold duplicates and may hold changes that don't touch the ticket.
pub fn fold_ticket(id: &TicketId, changes: &[ChangeRecord]) -> TicketState {
    fold_ticket_refs(id, &changes.iter().collect::<Vec<_>>())
}

/// [`fold_ticket`] over borrowed records.
pub fn fold_ticket_refs(id: &TicketId, changes: &[&ChangeRecord]) -> TicketState {
    TicketFold::new(id, changes).run()
}

/// The project state (format.md 8.8): config, asks and answers, from the project ops of
/// `changes` (any order; duplicates and ticket-only changes are fine).
pub fn fold_project(changes: &[ChangeRecord]) -> ProjectState {
    fold_project_refs(&changes.iter().collect::<Vec<_>>())
}

/// [`fold_project`] over borrowed records.
pub fn fold_project_refs(changes: &[&ChangeRecord]) -> ProjectState {
    let mut recs: Vec<&ChangeRecord> = changes
        .iter()
        .copied()
        .filter(|r| has_project_ops(r))
        .collect();
    sort_dedup(&mut recs);

    let mut ps = ProjectState::default();
    let mut answers: BTreeMap<OpId, Answer> = BTreeMap::new();
    for rec in recs {
        let actor = rec.change.actor.id();
        let hlc = rec.change.hlc;
        for (i, op) in rec.change.ops.iter().enumerate() {
            let op_id = || OpId::new(rec.id.clone(), i as u32);
            match op {
                Op::Config { key, value } => {
                    ps.config.insert(
                        key.clone(),
                        FieldValue {
                            value: value.clone(),
                            op: op_id(),
                            hlc,
                            actor: actor.clone(),
                        },
                    );
                }
                Op::Ask {
                    question,
                    options,
                    ticket,
                } => {
                    ps.asks.insert(
                        op_id(),
                        Ask {
                            id: op_id(),
                            hlc,
                            replica: Some(rec.change.replica.clone()),
                            actor: actor.clone(),
                            question: question.clone(),
                            options: options.clone(),
                            ticket: ticket.clone(),
                            answer: None,
                        },
                    );
                }
                Op::Answer { ask, text } => {
                    // The last answer in total order wins.
                    answers.insert(
                        ask.clone(),
                        Answer {
                            op: op_id(),
                            hlc,
                            actor: actor.clone(),
                            text: text.clone(),
                        },
                    );
                }
                _ => {}
            }
        }
    }
    // An answer counts only if its `ask` names an ask op in the set.
    for (ask, answer) in answers {
        if let Some(a) = ps.asks.get_mut(&ask) {
            a.answer = Some(answer);
        }
    }
    ps
}

/// The distinct tickets that a change's ops name (an `ask`'s ticket is only a reference and
/// doesn't count).
pub fn tickets_of(rec: &ChangeRecord) -> BTreeSet<&TicketId> {
    rec.change.ops.iter().filter_map(Op::ticket).collect()
}

/// Whether a change has a project op (`ask`, `answer` or `config`).
pub fn has_project_ops(rec: &ChangeRecord) -> bool {
    rec.change.ops.iter().any(|op| op.ticket().is_none())
}

/// The conflict ID (format.md 8.7): `cf-` and the first 12 hex characters of SHA-256 over the
/// canonical JSON of `[kind, ticket, field-or-null, [candidate op IDs in total order]]`.
pub fn conflict_id<S: AsRef<str>>(
    kind: &str,
    ticket: &str,
    field: Option<&str>,
    candidates: &[S],
) -> String {
    // The canonical JSON of an array of strings and null, written directly.
    let mut out = Vec::with_capacity(64 + 40 * candidates.len());
    out.push(b'[');
    canonical::write_json_string(kind, &mut out);
    out.push(b',');
    canonical::write_json_string(ticket, &mut out);
    out.push(b',');
    match field {
        Some(f) => canonical::write_json_string(f, &mut out),
        None => out.extend_from_slice(b"null"),
    }
    out.extend_from_slice(b",[");
    for (i, c) in candidates.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        canonical::write_json_string(c.as_ref(), &mut out);
    }
    out.extend_from_slice(b"]]");
    hashed_id_of_bytes(&out)
}

/// `cf-` and the first 12 hex characters of SHA-256 over the canonical JSON of `value`.
pub(crate) fn hashed_id(value: &Value) -> String {
    let bytes = canonical::to_canonical(value).expect("IDs and names are canonical JSON");
    hashed_id_of_bytes(&bytes)
}

fn hashed_id_of_bytes(bytes: &[u8]) -> String {
    let mut id = canonical::sha256_hex(bytes);
    id.truncate(12);
    format!("cf-{id}")
}

fn sort_dedup(recs: &mut Vec<&ChangeRecord>) {
    recs.sort_by(|a, b| a.order_key().cmp(&b.order_key()));
    recs.dedup_by(|a, b| a.id == b.id); // a set: duplicates count once
}

// --------------------------------------------------------- the ticket fold

/// A change that touches the ticket, indexed.
struct Chg<'a> {
    rec: &'a ChangeRecord,
    /// The replica, numbered among the changes of this ticket.
    rep: u32,
    hlc: Hlc,
    /// `seen`, restricted to the replicas of this ticket, sorted by replica number.
    seen: Vec<(u32, Hlc)>,
    actor: String,
}

/// An op that names the ticket.
struct TOp<'a> {
    ch: usize,
    idx: u32,
    op: &'a Op,
}

/// A conflict before its candidates are written out: op positions.
struct RawConflict<'a> {
    kind: ConflictKind,
    field: Option<&'a str>,
    cands: Vec<usize>,
    result: usize,
}

/// The `add` and `remove` ops per `(field, element)`, by op position.
type SetOps<'a> = HashMap<(&'a str, &'a str), (Vec<usize>, Vec<usize>)>;

/// The holder of a claim (8.6), by op position and change index.
struct Holder {
    op: usize,
    since: Hlc,
    last_change: usize,
    expires_ms: u64,
}

struct TicketFold<'a> {
    id: &'a TicketId,
    chg: Vec<Chg<'a>>,
    ops: Vec<TOp<'a>>,
}

impl<'a> TicketFold<'a> {
    fn new(id: &'a TicketId, changes: &[&'a ChangeRecord]) -> Self {
        let mut recs: Vec<&ChangeRecord> = changes
            .iter()
            .copied()
            .filter(|r| r.change.ops.iter().any(|op| op.ticket() == Some(id)))
            .collect();
        sort_dedup(&mut recs);

        let mut reps: HashMap<&str, u32> = HashMap::new();
        for r in &recs {
            let next = reps.len() as u32;
            reps.entry(r.change.replica.as_str()).or_insert(next);
        }
        let mut chg = Vec::with_capacity(recs.len());
        let mut ops = Vec::new();
        for (ci, rec) in recs.into_iter().enumerate() {
            let mut seen: Vec<(u32, Hlc)> = rec
                .change
                .seen
                .iter()
                .filter_map(|(r, h)| reps.get(r.as_str()).map(|&n| (n, *h)))
                .collect();
            seen.sort_unstable_by_key(|e| e.0);
            for (i, op) in rec.change.ops.iter().enumerate() {
                if op.ticket() == Some(id) {
                    ops.push(TOp {
                        ch: ci,
                        idx: i as u32,
                        op,
                    });
                }
            }
            chg.push(Chg {
                rec,
                rep: reps[rec.change.replica.as_str()],
                hlc: rec.change.hlc,
                seen,
                actor: rec.change.actor.id(),
            });
        }
        TicketFold { id, chg, ops }
    }

    /// Change `b` saw change `a` (section 6).
    fn saw(&self, b: usize, a: usize) -> bool {
        if a == b {
            return false;
        }
        let (ca, cb) = (&self.chg[a], &self.chg[b]);
        if ca.rep == cb.rep {
            return ca.hlc < cb.hlc;
        }
        match cb.seen.binary_search_by_key(&ca.rep, |e| e.0) {
            Ok(k) => ca.hlc <= cb.seen[k].1,
            Err(_) => false,
        }
    }

    fn concurrent(&self, a: usize, b: usize) -> bool {
        !self.saw(a, b) && !self.saw(b, a)
    }

    fn op_id(&self, p: usize) -> OpId {
        let o = &self.ops[p];
        OpId::new(self.chg[o.ch].rec.id.clone(), o.idx)
    }

    fn actor_of(&self, p: usize) -> &str {
        &self.chg[self.ops[p].ch].actor
    }

    fn run(self) -> TicketState {
        let mut st = TicketState::new(self.id.clone());
        if self.ops.is_empty() {
            return st;
        }
        let mut desc = DescVersions::new(&self);

        let mut created: Option<usize> = None;
        let mut creates: Vec<usize> = Vec::new();
        let mut winners: BTreeMap<&str, usize> = BTreeMap::new();
        let mut sets_by_field: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut set_deleted: Vec<usize> = Vec::new();
        let mut set_ops: SetOps = HashMap::new();
        let mut desc_ops: Vec<usize> = Vec::new();
        let mut text = String::new();
        let mut head: Option<usize> = None;
        let mut holder: Option<Holder> = None;
        let mut lost: Vec<usize> = Vec::new();
        let mut resolves: HashMap<&str, usize> = HashMap::new();
        let mut raw: Vec<RawConflict> = Vec::new();

        for p in 0..self.ops.len() {
            let c = self.ops[p].ch;
            match self.ops[p].op {
                Op::Create { .. } => {
                    created.get_or_insert(p);
                    creates.push(p);
                }
                Op::Set { field, value, .. } => {
                    if let Some(&x) = winners.get(field.as_str()) {
                        let xc = self.ops[x].ch;
                        if xc != c && set_value(self.ops[x].op) != value && self.concurrent(xc, c) {
                            raw.push(RawConflict {
                                kind: ConflictKind::Field,
                                field: Some(field.as_str()),
                                cands: vec![x, p],
                                result: p,
                            });
                        }
                    }
                    winners.insert(field.as_str(), p);
                    sets_by_field.entry(field.as_str()).or_default().push(p);
                    if field == "deleted" {
                        set_deleted.push(p);
                    }
                }
                Op::Add { field, value, .. } => {
                    set_ops
                        .entry((field.as_str(), value.as_str()))
                        .or_default()
                        .0
                        .push(p);
                }
                Op::Remove { field, value, .. } => {
                    set_ops
                        .entry((field.as_str(), value.as_str()))
                        .or_default()
                        .1
                        .push(p);
                }
                Op::Desc { text: theirs, .. } => {
                    desc_ops.push(p);
                    let j = desc.index_of[c].expect("a desc op has a desc index");
                    let base = desc.base_text(j);
                    let (result, overlap) = merge3(base, &text, theirs);
                    if overlap && let Some(h) = head {
                        raw.push(RawConflict {
                            kind: ConflictKind::Desc,
                            field: None,
                            cands: vec![h, p],
                            result: p,
                        });
                        st.notes.push(Note {
                            id: format!("rev:{}", self.chg[c].rec.id),
                            hlc: self.chg[c].hlc,
                            actor: self.actor_of(h).to_string(),
                            kind: "revision".into(),
                            body: std::mem::take(&mut text),
                        });
                    }
                    head = Some(p);
                    text = result;
                    desc.main_after.push(text.clone());
                }
                Op::Note { kind, body, .. } => st.notes.push(Note {
                    id: self.op_id(p).to_string(),
                    hlc: self.chg[c].hlc,
                    actor: self.chg[c].actor.clone(),
                    kind: kind.clone(),
                    body: body.clone(),
                }),
                Op::Claim {
                    lease_s, takeover, ..
                } => {
                    let expires_ms = self.chg[c].hlc.wall_ms + 1000 * u64::from(*lease_s);
                    let become_holder = Holder {
                        op: p,
                        since: self.chg[c].hlc,
                        last_change: c,
                        expires_ms,
                    };
                    match &mut holder {
                        None => holder = Some(become_holder),
                        Some(h) if self.actor_of(h.op) == self.chg[c].actor => {
                            h.expires_ms = expires_ms; // a renewal: `since` is unchanged
                            h.last_change = c;
                        }
                        Some(h) if self.chg[c].hlc.wall_ms >= h.expires_ms => {
                            holder = Some(become_holder); // the lease had expired
                        }
                        Some(h) if *takeover && self.saw(c, h.last_change) => {
                            holder = Some(become_holder);
                        }
                        Some(h) => {
                            lost.push(p);
                            if !self.saw(c, h.last_change) {
                                raw.push(RawConflict {
                                    kind: ConflictKind::Claim,
                                    field: None,
                                    cands: vec![h.op, p],
                                    result: h.op,
                                });
                            }
                        }
                    }
                }
                Op::Release { force, .. } => {
                    if let Some(h) = &holder
                        && (self.actor_of(h.op) == self.chg[c].actor
                            || (*force && self.saw(c, h.last_change)))
                    {
                        holder = None;
                    }
                }
                Op::Resolve { conflict, .. } => {
                    resolves.entry(conflict.as_str()).or_insert(p);
                }
                Op::Ask { .. } | Op::Answer { .. } | Op::Config { .. } => {}
            }
        }

        st.sets = self.finish_sets(set_ops);
        self.delete_conflicts(&set_deleted, &mut raw);
        self.create_conflict(&creates, &mut raw);

        // Conflict IDs; duplicates count once (the first one recorded).
        let mut conflicts: Vec<(String, RawConflict)> = Vec::with_capacity(raw.len());
        let mut ids: BTreeSet<String> = BTreeSet::new();
        for rc in raw {
            let cands: Vec<String> = rc
                .cands
                .iter()
                .map(|&p| self.op_id(p).to_string())
                .collect();
            let id = conflict_id(rc.kind.as_str(), self.id.as_str(), rc.field, &cands);
            if ids.insert(id.clone()) {
                conflicts.push((id, rc));
            }
        }

        let mut by_actor: HashMap<&str, Vec<usize>> = HashMap::new();
        if conflicts
            .iter()
            .any(|(_, rc)| rc.kind == ConflictKind::Claim)
        {
            for p in 0..self.ops.len() {
                by_actor.entry(self.actor_of(p)).or_default().push(p);
            }
        }
        let lists = ResolverLists {
            sets_by_field: &sets_by_field,
            desc_ops: &desc_ops,
            set_deleted: &set_deleted,
            by_actor: &by_actor,
        };
        let mut out: Vec<Conflict> = conflicts
            .into_iter()
            .map(|(id, rc)| {
                let resolved_by = match resolves.get(id.as_str()) {
                    Some(&p) => Some(p),
                    None => self.implicit_resolution(&rc, &lists),
                };
                self.conflict_out(id, rc, resolved_by)
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        st.conflicts = out;

        if let Some(p) = created {
            let c = &self.chg[self.ops[p].ch];
            st.exists = true;
            st.created = Some(Stamp {
                op: self.op_id(p),
                hlc: c.hlc,
                actor: c.actor.clone(),
            });
            st.created_replica = Some(c.rec.change.replica.clone());
        }
        let last = self.chg.last().expect("a ticket with ops has changes");
        st.updated = Some(last.hlc);
        st.updated_by = Some(last.actor.clone());
        st.fields = winners
            .into_iter()
            .map(|(field, p)| {
                let c = &self.chg[self.ops[p].ch];
                let fv = FieldValue {
                    value: set_value(self.ops[p].op).clone(),
                    op: self.op_id(p),
                    hlc: c.hlc,
                    actor: c.actor.clone(),
                };
                (field.to_string(), fv)
            })
            .collect();
        st.description = Description {
            text,
            head: head.map(|p| self.chg[self.ops[p].ch].rec.id.clone()),
        };
        st.claim = holder.map(|h| Claim {
            holder: self.actor_of(h.op).to_string(),
            op: self.op_id(h.op),
            since: h.since,
            last_change: self.chg[h.last_change].rec.id.clone(),
            expires_ms: h.expires_ms,
        });
        st.lost_claims = lost
            .into_iter()
            .map(|p| LostClaim {
                op: self.op_id(p),
                actor: self.actor_of(p).to_string(),
            })
            .collect();
        st
    }

    /// 8.3: e is in (ticket, field) if some add x of e is observed by no remove of e.
    fn finish_sets(&self, groups: SetOps) -> BTreeMap<String, BTreeSet<String>> {
        let mut sets: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for ((field, element), (adds, removes)) in groups {
            if adds.is_empty() {
                continue;
            }
            let member = removes.is_empty() || {
                // The frontier of the removes: for each replica, the greatest HLC some remove
                // saw of it (inclusive), the greatest HLC of a remove it wrote (exclusive), and
                // per change the greatest op index of a remove in it.
                let mut incl: HashMap<u32, Hlc> = HashMap::new();
                let mut excl: HashMap<u32, Hlc> = HashMap::new();
                let mut in_change: HashMap<usize, u32> = HashMap::new();
                for &r in &removes {
                    let rc = &self.chg[self.ops[r].ch];
                    let e = excl.entry(rc.rep).or_insert(rc.hlc);
                    *e = (*e).max(rc.hlc);
                    for &(rep, h) in &rc.seen {
                        let e = incl.entry(rep).or_insert(h);
                        *e = (*e).max(h);
                    }
                    let e = in_change.entry(self.ops[r].ch).or_insert(self.ops[r].idx);
                    *e = (*e).max(self.ops[r].idx);
                }
                adds.iter().any(|&x| {
                    let xo = &self.ops[x];
                    let xc = &self.chg[xo.ch];
                    let observed = in_change.get(&xo.ch).is_some_and(|&i| i > xo.idx)
                        || excl.get(&xc.rep).is_some_and(|&h| xc.hlc < h)
                        || incl.get(&xc.rep).is_some_and(|&h| xc.hlc <= h);
                    !observed
                })
            };
            if member {
                sets.entry(field.to_string())
                    .or_default()
                    .insert(element.to_string());
            }
        }
        sets
    }

    /// 8.7 `delete`: for every `set deleted = true` op d, the first op (other than `set
    /// deleted` ops) of every other change concurrent with d's change.
    fn delete_conflicts(&self, set_deleted: &[usize], raw: &mut Vec<RawConflict<'a>>) {
        let tombstones: Vec<usize> = set_deleted
            .iter()
            .copied()
            .filter(|&p| set_value(self.ops[p].op) == &Value::Bool(true))
            .collect();
        if tombstones.is_empty() {
            return;
        }
        let mut first: Vec<Option<usize>> = vec![None; self.chg.len()];
        for (p, o) in self.ops.iter().enumerate() {
            if !is_set_deleted(o.op) && first[o.ch].is_none() {
                first[o.ch] = Some(p);
            }
        }
        for d in tombstones {
            let dc = self.ops[d].ch;
            let mut cands: Vec<usize> = first
                .iter()
                .enumerate()
                .filter_map(|(c, f)| f.filter(|_| c != dc && self.concurrent(c, dc)))
                .collect();
            if cands.is_empty() {
                continue;
            }
            cands.push(d);
            cands.sort_unstable();
            raw.push(RawConflict {
                kind: ConflictKind::Delete,
                field: None,
                cands,
                result: d,
            });
        }
    }

    /// 8.7 `create`: two creates in concurrent changes; the candidates are all creates.
    fn create_conflict(&self, creates: &[usize], raw: &mut Vec<RawConflict<'a>>) {
        let collision = creates.iter().enumerate().any(|(i, &a)| {
            creates[i + 1..]
                .iter()
                .any(|&b| self.concurrent(self.ops[a].ch, self.ops[b].ch))
        });
        if collision {
            raw.push(RawConflict {
                kind: ConflictKind::Create,
                field: None,
                cands: creates.to_vec(),
                result: creates[0],
            });
        }
    }

    /// 8.7: the first op of the right kind whose change saw every candidate's change.
    fn implicit_resolution(&self, rc: &RawConflict, lists: &ResolverLists) -> Option<usize> {
        let empty: &[usize] = &[];
        let list: &[usize] = match rc.kind {
            ConflictKind::Field => lists
                .sets_by_field
                .get(rc.field.unwrap_or(""))
                .map_or(empty, Vec::as_slice),
            ConflictKind::Desc => lists.desc_ops,
            ConflictKind::Delete => lists.set_deleted,
            ConflictKind::Claim => {
                let loser = self.actor_of(*rc.cands.last().expect("a claim conflict"));
                lists.by_actor.get(loser).map_or(empty, Vec::as_slice)
            }
            ConflictKind::Create => empty,
        };
        // A change that saw another sorts after it, so only ops after every candidate count.
        let last = *rc.cands.iter().max().expect("conflicts have candidates");
        let start = list.partition_point(|&p| p <= last);
        list[start..].iter().copied().find(|&p| {
            let pc = self.ops[p].ch;
            rc.cands.iter().all(|&q| self.saw(pc, self.ops[q].ch))
        })
    }

    fn conflict_out(&self, id: String, rc: RawConflict, resolved_by: Option<usize>) -> Conflict {
        let candidates = rc
            .cands
            .iter()
            .map(|&p| {
                let c = &self.chg[self.ops[p].ch];
                Candidate {
                    op: self.op_id(p),
                    hlc: c.hlc,
                    actor: c.actor.clone(),
                    value: (rc.kind == ConflictKind::Field)
                        .then(|| set_value(self.ops[p].op).clone()),
                }
            })
            .collect();
        Conflict {
            id,
            kind: rc.kind,
            ticket: self.id.clone(),
            field: rc.field.map(str::to_string),
            candidates,
            result: Some(self.op_id(rc.result)),
            resolved_by: resolved_by.map(|p| self.op_id(p)),
        }
    }
}

struct ResolverLists<'l, 'a> {
    sets_by_field: &'l HashMap<&'a str, Vec<usize>>,
    desc_ops: &'l [usize],
    set_deleted: &'l [usize],
    by_actor: &'l HashMap<&'a str, Vec<usize>>,
}

fn set_value(op: &Op) -> &Value {
    match op {
        Op::Set { value, .. } => value,
        _ => unreachable!("not a set op"),
    }
}

fn is_set_deleted(op: &Op) -> bool {
    matches!(op, Op::Set { field, .. } if field == "deleted")
}

// ------------------------------------------------- 8.5 description versions

/// The version texts of the `desc` changes of one ticket (format.md 8.5): `versions[B]` is the
/// description text of the fold of B together with every change B saw.
///
/// Within one replica the `desc` changes B saw are a prefix (in HLC order), so B's causal past
/// is a vector of prefix lengths, one per replica. The fold of that set, in total order, walks
/// back from its latest member to the first member m where a fold is already known: the
/// members up to m are exactly m's past plus m (then it is `versions[m]`), or exactly every
/// desc up to m (then it is the main fold's text after m). Only the members after m are
/// merged, so a writer that had synced everything costs one merge.
struct DescVersions<'a> {
    /// Per change of the ticket: its desc index, if it has a `desc` op on the ticket.
    index_of: Vec<Option<usize>>,
    items: Vec<DescItem<'a>>,
    versions: Vec<String>,
    /// The main fold's text after each desc, in total order (pushed by the fold as it goes).
    main_after: Vec<String>,
}

struct DescItem<'a> {
    text: &'a str,
    /// The desc replica (numbered among the replicas that wrote a `desc`).
    rep: usize,
    /// The position in its replica's list.
    pos: u32,
    /// The base change's desc index, if the base names a `desc` change of this ticket that
    /// this change saw.
    base: Option<usize>,
    /// Per desc replica: how many of its `desc` changes this change saw.
    past: Vec<u32>,
}

impl<'a> DescVersions<'a> {
    fn new(f: &TicketFold<'a>) -> Self {
        let mut index_of = vec![None; f.chg.len()];
        let mut descs: Vec<(usize, &'a str, Option<&'a str>)> = Vec::new();
        for o in &f.ops {
            if let Op::Desc { text, base, .. } = o.op {
                index_of[o.ch] = Some(descs.len());
                descs.push((o.ch, text.as_str(), base.as_ref().map(|b| b.as_str())));
            }
        }
        if descs.is_empty() {
            return DescVersions {
                index_of,
                items: Vec::new(),
                versions: Vec::new(),
                main_after: Vec::new(),
            };
        }
        // Desc replicas: ticket replica number -> desc replica number. Per desc replica, the
        // desc indices of that replica in total order.
        let mut rep_of: HashMap<u32, usize> = HashMap::new();
        let mut rep_lists: Vec<Vec<usize>> = Vec::new();
        let mut desc_reps: Vec<u32> = Vec::new();
        let mut positions = Vec::with_capacity(descs.len());
        for (j, &(ch, _, _)) in descs.iter().enumerate() {
            let r = f.chg[ch].rep;
            let dr = *rep_of.entry(r).or_insert_with(|| {
                rep_lists.push(Vec::new());
                desc_reps.push(r);
                rep_lists.len() - 1
            });
            positions.push((dr, rep_lists[dr].len() as u32));
            rep_lists[dr].push(j);
        }
        let by_id: HashMap<&str, usize> = f
            .chg
            .iter()
            .enumerate()
            .map(|(i, c)| (c.rec.id.as_str(), i))
            .collect();
        let items = descs
            .iter()
            .enumerate()
            .map(|(j, &(ch, text, base))| {
                let c = &f.chg[ch];
                let past: Vec<u32> = desc_reps
                    .iter()
                    .zip(&rep_lists)
                    .map(|(&r, list)| {
                        let n = if r == c.rep {
                            list.partition_point(|&m| f.chg[descs[m].0].hlc < c.hlc)
                        } else {
                            match c.seen.binary_search_by_key(&r, |e| e.0) {
                                Ok(k) => {
                                    let s = c.seen[k].1;
                                    list.partition_point(|&m| f.chg[descs[m].0].hlc <= s)
                                }
                                Err(_) => 0,
                            }
                        };
                        n as u32
                    })
                    .collect();
                let (rep, pos) = positions[j];
                let base = base
                    .and_then(|b| by_id.get(b))
                    .and_then(|&bc| index_of[bc].filter(|_| f.saw(ch, bc)));
                DescItem {
                    text,
                    rep,
                    pos,
                    base,
                    past,
                }
            })
            .collect();
        DescVersions {
            index_of,
            items,
            versions: Vec::new(),
            main_after: Vec::with_capacity(descs.len()),
        }
    }

    /// The base text of desc `j` (8.5 step 1): the version of its base, or `""`.
    fn base_text(&mut self, j: usize) -> &str {
        match self.items[j].base {
            Some(m) => {
                self.compute_up_to(m);
                &self.versions[m]
            }
            None => "",
        }
    }

    /// Computes the versions of descs `0..=k`, in total order: each needs only earlier ones.
    fn compute_up_to(&mut self, k: usize) {
        while self.versions.len() <= k {
            let v = self.version(self.versions.len());
            self.versions.push(v);
        }
    }

    /// Whether `set` (prefix lengths), whose latest member is desc `j`, is exactly the past of
    /// `j` plus `j`. Since `j` is the latest member, `set[rep] == pos + 1`, so equality also
    /// means that `j`'s past holds every earlier desc of its replica: when another change of the
    /// same replica has the same HLC and sorts first, `j`'s past plus `j` is not a prefix, and
    /// this is false.
    fn is_full(&self, j: usize, set: &[u32]) -> bool {
        let it = &self.items[j];
        set.iter()
            .zip(&it.past)
            .enumerate()
            .all(|(r, (&s, &p))| s == p + u32::from(r == it.rep))
    }

    /// `versions[k]`, given `versions[..k]` and the main fold's texts after descs `..k`.
    fn version(&self, k: usize) -> String {
        let mut cur = self.items[k].past.clone();
        let mut remaining: u64 = cur.iter().map(|&n| u64::from(n)).sum();
        let mut tail: Vec<usize> = Vec::new();
        let mut start: Option<&str> = None;
        let mut j = k;
        // Walk back through the members of k's past, from the latest.
        while remaining > 0 && j > 0 {
            j -= 1;
            let it = &self.items[j];
            if it.pos >= cur[it.rep] {
                continue; // not a member
            }
            // The members are descs 0..=j, all of them: the main fold's text after j.
            if remaining == j as u64 + 1
                && let Some(t) = self.main_after.get(j)
            {
                start = Some(t);
                break;
            }
            if self.is_full(j, &cur) {
                start = Some(&self.versions[j]);
                break;
            }
            tail.push(j);
            cur[it.rep] -= 1;
            remaining -= 1;
        }
        let mut text = start.map_or_else(String::new, str::to_string);
        for &j in tail.iter().rev().chain(std::iter::once(&k)) {
            let base = self.items[j].base.map_or("", |m| self.versions[m].as_str());
            text = merge3(base, &text, self.items[j].text).0;
        }
        text
    }
}
