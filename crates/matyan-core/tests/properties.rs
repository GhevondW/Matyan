//! Property tests on random multi-replica histories, written by a small simulator (like
//! `tools/refimpl/matyan_ref/sim.py`): replicas with skewed clocks write valid changes with
//! HLCs from the generation rule and correct `seen` vectors (full or minimal), and sync with
//! each other at random.
//!
//! Properties: the fold is the same for every order and every partition of the set; the
//! per-ticket fold equals the whole fold; an incremental index (refold only the touched
//! tickets) equals the full fold; HLCs grow per replica; and the fold equals a naive,
//! line-by-line port of the reference implementation, also on odd histories (two writers with
//! one replica ID, `seen` vectors that drop or overstate entries).

mod common;
mod naive;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use common::{Index, Rng, canon, json_diff};
use matyan_core::dump::{dump_state, dump_ticket};
use matyan_core::fold::{fold, fold_refs, fold_ticket, fold_ticket_refs, tickets_of};
use matyan_core::merge3::{merge3, merge3_full};
use matyan_core::validate::{decode_change_file, encode_valid};
use matyan_core::{
    Actor, ActorKind, Change, ChangeId, ChangeRecord, Hlc, Op, OpId, ReplicaId, State, TicketId,
};
use proptest::prelude::*;
use serde_json::{Value, json};

const BASE_MS: u64 = 1_797_724_800_000; // 2026-12-20T00:00:00.000Z
const TICKETS: [&str; 4] = ["mt-0001", "mt-0002", "mt-0003", "mt-0004"];
const REPLICAS: [&str; 4] = ["alpha", "bravo", "charlie", "delta"];

// --------------------------------------------------------------- simulator

#[derive(Debug, Clone)]
struct OpSpec {
    kind: u8,
    ticket: u8,
    a: u8,
    b: u8,
}

#[derive(Debug, Clone)]
enum Action {
    Write {
        replica: usize,
        ops: Vec<OpSpec>,
        minimal_seen: bool,
        /// Odd histories only: 0 = honest; otherwise drop or overstate `seen` entries.
        lie: u8,
    },
    Sync(usize, usize),
    Pull(usize, usize),
    Tick(u32),
}

struct Writer {
    replica: ReplicaId,
    skew_ms: i64,
    held: BTreeMap<ChangeId, usize>,
    /// HLCs of this writer's changes, in write order.
    written: Vec<Hlc>,
}

struct Sim {
    now: u64,
    writers: Vec<Writer>,
    all: Vec<ChangeRecord>,
    /// For each change: the greatest HLC its writer held when it wrote it.
    held_max_at_write: Vec<Option<Hlc>>,
}

impl Sim {
    /// Four writers; with `odd`, the fourth uses the first one's replica ID.
    fn new(odd: bool) -> Self {
        let skews = [0, -3_000, 5_000, 0];
        let writers = (0..4)
            .map(|i| Writer {
                replica: REPLICAS[if odd && i == 3 { 0 } else { i }].parse().unwrap(),
                skew_ms: skews[i],
                held: BTreeMap::new(),
                written: Vec::new(),
            })
            .collect();
        Sim {
            now: BASE_MS,
            writers,
            all: Vec::new(),
            held_max_at_write: Vec::new(),
        }
    }

    fn held_records(&self, w: usize) -> Vec<&ChangeRecord> {
        self.writers[w]
            .held
            .values()
            .map(|&i| &self.all[i])
            .collect()
    }

    fn run(&mut self, actions: &[Action]) {
        for a in actions {
            match a {
                Action::Tick(ms) => self.now += u64::from(*ms),
                Action::Sync(x, y) => {
                    let mut union = self.writers[*x].held.clone();
                    union.extend(self.writers[*y].held.clone());
                    self.writers[*x].held = union.clone();
                    self.writers[*y].held = union;
                }
                Action::Pull(dst, src) => {
                    let src = self.writers[*src].held.clone();
                    self.writers[*dst].held.extend(src);
                }
                Action::Write {
                    replica,
                    ops,
                    minimal_seen,
                    lie,
                } => self.write(*replica, ops, *minimal_seen, *lie),
            }
        }
    }

    fn write(&mut self, w: usize, specs: &[OpSpec], minimal_seen: bool, lie: u8) {
        let held = self.held_records(w);
        let local = fold_refs(&held);
        let last = held.iter().map(|r| r.change.hlc).max();
        let clock = self.now.saturating_add_signed(self.writers[w].skew_ms);
        let hlc = Hlc::generate(last, clock).unwrap();
        let me = self.writers[w].replica.clone();

        let mut ops = Vec::new();
        let mut once: BTreeSet<(&str, TicketId)> = BTreeSet::new();
        for s in specs {
            let op = make_op(s, &local, &held, w);
            let key = match &op {
                Op::Create { ticket } => Some(("create", ticket.clone())),
                Op::Desc { ticket, .. } => Some(("desc", ticket.clone())),
                _ => None,
            };
            // At most one create and one desc per ticket per change.
            if key.is_some_and(|k| !once.insert(k)) {
                continue;
            }
            ops.push(op);
        }
        if ops.is_empty() {
            return;
        }

        // `seen`: the greatest HLC held per other replica; minimal keeps only the replicas
        // with a held change on a ticket this change touches (format.md section 6).
        let mut greatest: BTreeMap<ReplicaId, Hlc> = BTreeMap::new();
        for r in &held {
            if r.change.replica != me {
                let e = greatest
                    .entry(r.change.replica.clone())
                    .or_insert(r.change.hlc);
                *e = (*e).max(r.change.hlc);
            }
        }
        let touched: BTreeSet<&TicketId> = ops.iter().filter_map(Op::ticket).collect();
        let mut seen: BTreeMap<ReplicaId, Hlc> = if minimal_seen {
            let keep: BTreeSet<&ReplicaId> = held
                .iter()
                .filter(|r| r.change.replica != me)
                .filter(|r| {
                    r.change
                        .ops
                        .iter()
                        .any(|o| o.ticket().is_some_and(|t| touched.contains(t)))
                })
                .map(|r| &r.change.replica)
                .collect();
            greatest
                .iter()
                .filter(|(r, _)| keep.contains(r))
                .map(|(r, h)| (r.clone(), *h))
                .collect()
        } else {
            greatest
        };
        if lie != 0 {
            // An odd writer: drop an entry, or claim more than it held (still < its hlc).
            let keys: Vec<ReplicaId> = seen.keys().cloned().collect();
            if lie % 2 == 1 && !keys.is_empty() {
                seen.remove(&keys[lie as usize % keys.len()]);
            } else if hlc.wall_ms > 0 {
                let other: ReplicaId = REPLICAS[lie as usize % 4].parse().unwrap();
                if other != me {
                    seen.insert(other, Hlc::new(hlc.wall_ms - 1, 0));
                }
            }
        }

        let change = Change {
            v: 1,
            hlc,
            replica: me,
            actor: actor(w, specs[0].a),
            seen,
            ops,
            extra: BTreeMap::new(),
        };
        let (path, bytes, record) =
            encode_valid(&change).expect("the simulator writes valid changes");
        let back = decode_change_file(&path, &bytes).expect("and they read back");
        assert_eq!(back, record);
        let i = self.all.len();
        self.writers[w].held.insert(record.id.clone(), i);
        self.writers[w].written.push(hlc);
        self.all.push(record);
        self.held_max_at_write.push(last);
    }
}

fn actor(w: usize, a: u8) -> Actor {
    Actor {
        kind: if w == 2 {
            ActorKind::Human
        } else {
            ActorKind::Agent
        },
        name: if w == 2 {
            "sam".into()
        } else {
            "claude-code".into()
        },
        machine: format!("m{w}"),
        model: None,
        session: (w != 2).then(|| format!("s{}", a % 2)),
        extra: BTreeMap::new(),
    }
}

fn tid(i: u8) -> TicketId {
    TICKETS[i as usize % TICKETS.len()].parse().unwrap()
}

fn make_op(s: &OpSpec, local: &State, held: &[&ChangeRecord], w: usize) -> Op {
    let ticket = tid(s.ticket);
    let (a, b) = (s.a, s.b);
    let st = local.tickets.get(&ticket);
    match s.kind % 19 {
        0 => Op::Create { ticket },
        1 if a % 4 == 3 => set(ticket, "estimate", json!({"h": b % 3})),
        1 => set(ticket, "title", json!(format!("Title {}", a % 4))),
        2 => set(
            ticket,
            "status",
            json!(
                [
                    "todo",
                    "in_progress",
                    "review",
                    "done",
                    "cancelled",
                    "doing"
                ][a as usize % 6]
            ),
        ),
        3 => set(ticket, "priority", json!(a % 5)),
        4 => set(
            ticket,
            "assignee",
            if a % 3 == 0 {
                Value::Null
            } else {
                json!(format!("dev{}", a % 3))
            },
        ),
        5 => set(ticket, "deleted", json!(a % 3 == 0)),
        6 => set(ticket, "deleted", json!(a % 2 == 0)),
        7 | 8 => {
            let label = ["core", "ui", "m1"][a as usize % 3].to_string();
            if s.kind % 19 == 7 {
                Op::Add {
                    ticket,
                    field: "labels".into(),
                    value: label,
                }
            } else {
                Op::Remove {
                    ticket,
                    field: "labels".into(),
                    value: label,
                }
            }
        }
        9 | 10 => {
            let dep = tid(a).to_string();
            if s.kind % 19 == 9 {
                Op::Add {
                    ticket,
                    field: "deps".into(),
                    value: dep,
                }
            } else {
                Op::Remove {
                    ticket,
                    field: "deps".into(),
                    value: dep,
                }
            }
        }
        11 | 12 => {
            let (head, text) = st.map_or((None, String::new()), |t| {
                (t.description.head.clone(), t.description.text.clone())
            });
            let older = held
                .iter()
                .filter(|r| {
                    r.change
                        .ops
                        .iter()
                        .any(|o| matches!(o, Op::Desc { ticket: t, .. } if *t == ticket))
                })
                .nth(a as usize % 3)
                .copied();
            match (b % 9, older) {
                (0, _) => Op::Desc {
                    ticket,
                    base: None,
                    text: edit(&text, a, b),
                },
                // A stale session: it read the description at an older change and edits that
                // text (mcp.md 3.6), so its text lacks what arrived since.
                (1 | 2, Some(old)) => {
                    let past: Vec<&ChangeRecord> = held
                        .iter()
                        .copied()
                        .filter(|r| r.id == old.id || matyan_core::causality::saw(old, r))
                        .collect();
                    let then = fold_ticket_refs(&ticket, &past).description.text;
                    Op::Desc {
                        ticket,
                        base: Some(old.id.clone()),
                        text: edit(&then, a, b),
                    }
                }
                _ => Op::Desc {
                    ticket,
                    base: head,
                    text: edit(&text, a, b),
                },
            }
        }
        13 => Op::Note {
            ticket,
            kind: ["comment", "handoff", "worklog"][a as usize % 3].into(),
            body: format!("note {a} by {w}"),
        },
        14 => Op::Claim {
            ticket,
            lease_s: 60 + 60 * u32::from(a % 20),
            takeover: b % 3 == 0,
        },
        15 => Op::Release {
            ticket,
            force: b % 3 == 0,
        },
        16 => {
            let open: Vec<&str> = st
                .map(|t| t.conflicts.iter().map(|c| c.id.as_str()).collect())
                .unwrap_or_default();
            let conflict = if open.is_empty() || b % 5 == 0 {
                format!("cf-{:012x}", u64::from(a) * 7919 + u64::from(b))
            } else {
                open[a as usize % open.len()].to_string()
            };
            Op::Resolve {
                ticket,
                conflict,
                choice: ["keep", "ours", "theirs", "edit", "dismiss"][b as usize % 5].into(),
                pick: None,
            }
        }
        17 => {
            if b % 2 == 0 {
                Op::Ask {
                    question: format!("Question {a}?"),
                    options: if a % 2 == 0 {
                        vec!["yes".into(), "no".into()]
                    } else {
                        vec![]
                    },
                    ticket: (a % 3 == 0).then_some(ticket),
                }
            } else {
                let asks: Vec<&OpId> = local.project.asks.keys().collect();
                let ask = if asks.is_empty() || a % 4 == 0 {
                    format!("{:032x}/0", u64::from(a) + 1).parse().unwrap()
                } else {
                    asks[a as usize % asks.len()].clone()
                };
                Op::Answer {
                    ask,
                    text: format!("answer {b}"),
                }
            }
        }
        _ => {
            let (key, value) = match a % 5 {
                0 => ("lease_s", json!(60 + u32::from(b) * 10)),
                1 => (
                    "statuses",
                    json!([{"name": "todo", "category": "todo"},
                           {"name": "doing", "category": "active"},
                           {"name": "done", "category": "done"}]),
                ),
                2 => ("default_status", json!(["todo", "doing"][b as usize % 2])),
                3 => ("ui.theme", json!({"dark": b % 2 == 0})),
                _ => ("lease_s", Value::Null),
            };
            Op::Config {
                key: key.into(),
                value,
            }
        }
    }
}

fn set(ticket: TicketId, field: &str, value: Value) -> Op {
    Op::Set {
        ticket,
        field: field.into(),
        value,
    }
}

/// A small edit of a description, so that concurrent edits sometimes merge cleanly and
/// sometimes overlap.
fn edit(text: &str, a: u8, b: u8) -> String {
    let mut lines: Vec<String> = matyan_core::merge3::lines(text)
        .into_iter()
        .map(str::to_string)
        .collect();
    let n = lines.len();
    match a % 6 {
        0 => lines.push(format!("line {b}\n")),
        1 if n > 0 => lines[b as usize % n] = format!("edit {a} {b}\n"),
        2 if n > 0 => {
            lines.remove(b as usize % n);
        }
        3 => lines.insert(0, format!("top {b}\n")),
        4 => return format!("fresh {b}\nsecond\n"),
        _ => lines.push(format!("tail {a}")), // no final line feed
    }
    lines.concat()
}

// --------------------------------------------------------------- strategies

fn op_spec() -> impl Strategy<Value = OpSpec> {
    (any::<u8>(), 0u8..4, any::<u8>(), any::<u8>()).prop_map(|(kind, ticket, a, b)| OpSpec {
        kind,
        ticket,
        a,
        b,
    })
}

fn action(odd: bool) -> impl Strategy<Value = Action> {
    let lie = if odd { 0u8..6 } else { 0u8..1 };
    prop_oneof![
        8 => (0usize..4, prop::collection::vec(op_spec(), 1..5), any::<bool>(), lie)
            .prop_map(|(replica, ops, minimal_seen, lie)| Action::Write {
                replica, ops, minimal_seen, lie: if lie % 3 == 0 { 0 } else { lie },
            }),
        3 => (0usize..4, 0usize..4).prop_map(|(a, b)| Action::Sync(a, b)),
        1 => (0usize..4, 0usize..4).prop_map(|(a, b)| Action::Pull(a, b)),
        3 => prop_oneof![0u32..5, 0u32..2_000, 0u32..200_000].prop_map(Action::Tick),
    ]
}

/// A history that starts with a few creates, so that most ops land on existing tickets.
fn history(odd: bool) -> impl Strategy<Value = Vec<Action>> {
    prop::collection::vec(action(odd), 5..45).prop_map(|mut actions| {
        let creates = (0..4u8).map(|i| Action::Write {
            replica: i as usize % 2,
            ops: vec![OpSpec {
                kind: 0,
                ticket: i,
                a: 0,
                b: 0,
            }],
            minimal_seen: false,
            lie: 0,
        });
        let mut out: Vec<Action> = creates.collect();
        out.append(&mut actions);
        out
    })
}

// --------------------------------------------------------------- properties

fn dump(state: &State) -> String {
    canon(&dump_state(state))
}

fn assert_same(what: &str, expected: &State, actual: &State) -> Result<(), TestCaseError> {
    let (e, a) = (dump_state(expected), dump_state(actual));
    if canon(&e) != canon(&a) {
        return Err(TestCaseError::fail(format!(
            "{what}:\n  {}",
            json_diff(&e, &a).join("\n  ")
        )));
    }
    Ok(())
}

fn check_history(sim: &Sim, seed: u64) -> Result<(), TestCaseError> {
    let all = &sim.all;
    let whole = fold(all);

    // HLC generation: every write is after everything its writer held, and grows per writer.
    for (i, rec) in all.iter().enumerate() {
        if let Some(last) = sim.held_max_at_write[i] {
            prop_assert!(
                rec.change.hlc > last,
                "hlc {} not after {}",
                rec.change.hlc,
                last
            );
        }
    }
    for w in &sim.writers {
        prop_assert!(
            w.written.windows(2).all(|p| p[0] < p[1]),
            "HLCs of one writer grow"
        );
    }

    // Order: shuffles and duplicates give the same state.
    let mut rng = Rng::new(seed);
    for _ in 0..4 {
        let mut shuffled: Vec<&ChangeRecord> = all.iter().collect();
        rng.shuffle(&mut shuffled);
        assert_same("shuffled", &whole, &fold_refs(&shuffled))?;
    }

    // Per ticket: from every change, or only from the ones that touch it.
    for (id, t) in &whole.tickets {
        prop_assert_eq!(&fold_ticket(id, all), t);
        let touching: Vec<&ChangeRecord> =
            all.iter().filter(|r| tickets_of(r).contains(id)).collect();
        prop_assert_eq!(&fold_ticket_refs(id, &touching), t);
    }

    // Incremental, in write (arrival) order, one change at a time.
    let mut ix = Index::new();
    for rec in all {
        let touched = ix.ingest(std::slice::from_ref(rec));
        let want: BTreeSet<TicketId> = tickets_of(rec).into_iter().cloned().collect();
        prop_assert_eq!(touched, want);
    }
    assert_same("incremental", &whole, &ix.state())?;

    // Each replica's view, ingested in its own order, then the rest: the same.
    for w in 0..sim.writers.len() {
        let mut ix = Index::new();
        let mine: Vec<ChangeRecord> = sim.held_records(w).into_iter().cloned().collect();
        ix.ingest(&mine);
        assert_same("replica view", &fold(&mine), &ix.state())?;
        ix.ingest(all);
        assert_same("replica view + rest", &whole, &ix.state())?;
    }

    // Partitions into 2 to 4 parts, folded apart and joined.
    if all.len() >= 2 {
        for _ in 0..3 {
            let parts = 2 + rng.below(3);
            let mut buckets: Vec<Vec<ChangeRecord>> = vec![Vec::new(); parts];
            for rec in all {
                buckets[rng.below(parts)].push(rec.clone());
            }
            let mut indexes: Vec<Index> = buckets
                .iter()
                .map(|b| {
                    let mut ix = Index::new();
                    ix.ingest(b);
                    ix
                })
                .collect();
            let mut into = indexes.pop().unwrap();
            rng.shuffle(&mut indexes);
            for ix in &indexes {
                into.ingest(ix.changes());
            }
            assert_same("partition", &whole, &into.state())?;
        }
    }

    // The naive port of the reference implementation agrees, ticket by ticket.
    for (id, t) in &whole.tickets {
        let naive = naive::fold_ticket_dump(id, all);
        let real = t.exists.then(|| dump_ticket(t));
        if naive.as_ref().map(canon) != real.as_ref().map(canon) {
            let diff = match (&naive, &real) {
                (Some(n), Some(r)) => json_diff(n, r).join("\n  "),
                _ => format!(
                    "existence: naive {} real {}",
                    naive.is_some(),
                    real.is_some()
                ),
            };
            return Err(TestCaseError::fail(format!(
                "naive fold differs on {id}:\n  {diff}"
            )));
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    /// Honest histories: full and minimal `seen` vectors, random syncs and skewed clocks.
    #[test]
    fn honest_histories_converge(actions in history(false), seed in any::<u64>()) {
        let mut sim = Sim::new(false);
        sim.run(&actions);
        check_history(&sim, seed)?;
    }

    /// Odd histories: two writers share a replica ID (so one replica can have two changes with
    /// one HLC), and some `seen` vectors drop entries or claim more than was held.
    #[test]
    fn odd_histories_match_the_reference(actions in history(true), seed in any::<u64>()) {
        let mut sim = Sim::new(true);
        sim.run(&actions);
        check_history(&sim, seed)?;
    }

    /// merge3's shortcuts and prefix trimming give the full algorithm's answer.
    #[test]
    fn merge3_shortcuts_are_exact(
        base in prop::collection::vec(0u8..4, 0..8),
        ours in prop::collection::vec(0u8..4, 0..8),
        theirs in prop::collection::vec(0u8..4, 0..8),
        tail in any::<bool>(),
    ) {
        let text = |ls: &[u8]| {
            let mut s: String = ls.iter().map(|l| format!("{}\n", ["a", "b", "", "c"][*l as usize])).collect();
            if tail { s.push('x'); }
            s
        };
        let (b, o, t) = (text(&base), text(&ours), text(&theirs));
        prop_assert_eq!(merge3(&b, &o, &t), merge3_full(&b, &o, &t));
        prop_assert_eq!(merge3(&b, &o, &o), (o.clone(), false));
        prop_assert_eq!(merge3(&b, &b, &t), (t.clone(), false));
    }
}

/// HLC generation is monotonic: a replica's next HLC is greater than everything it held.
#[test]
fn hlc_generation_is_monotonic() {
    let mut rng = Rng::new(7);
    let mut last: Option<Hlc> = None;
    for _ in 0..10_000 {
        let now = BASE_MS + rng.below(5_000) as u64;
        let next = Hlc::generate(last, now).unwrap();
        if let Some(l) = last {
            assert!(next > l);
        }
        // Sometimes another replica's greater HLC arrives by sync.
        last = Some(if rng.below(10) == 0 {
            next.max(Hlc::new(now + rng.below(3_000) as u64, rng.below(3) as u32))
        } else {
            next
        });
    }
}

/// A ticket with hundreds of changes folds quickly: about 600 changes from three replicas
/// with sets, notes, claims, field writes and description edits, some of them concurrent.
#[test]
fn a_busy_ticket_folds_fast() {
    let actions: Vec<Action> = {
        let mut rng = Rng::new(42);
        let mut out = vec![Action::Write {
            replica: 0,
            ops: vec![OpSpec {
                kind: 0,
                ticket: 0,
                a: 0,
                b: 0,
            }],
            minimal_seen: false,
            lie: 0,
        }];
        for i in 0..600 {
            let kind = [1, 2, 3, 7, 8, 11, 11, 13, 14, 15][rng.below(10)];
            out.push(Action::Write {
                replica: rng.below(3),
                ops: vec![OpSpec {
                    kind,
                    ticket: 0,
                    a: rng.below(256) as u8,
                    b: 2 + rng.below(200) as u8,
                }],
                minimal_seen: true,
                lie: 0,
            });
            out.push(Action::Tick(1 + rng.below(3_000) as u32));
            if i % 7 == 0 {
                out.push(Action::Sync(rng.below(3), rng.below(3)));
            }
        }
        out
    };
    let mut sim = Sim::new(false);
    sim.run(&actions);
    let id = tid(0);
    let t0 = Instant::now();
    let rounds = 20;
    let mut state = None;
    for _ in 0..rounds {
        state = Some(fold_ticket(&id, &sim.all));
    }
    let per_fold = t0.elapsed() / rounds;
    let state = state.unwrap();
    eprintln!(
        "busy ticket: {} changes, {} notes, {} conflicts, desc {} bytes: {per_fold:?} per fold",
        sim.all.len(),
        state.notes.len(),
        state.conflicts.len(),
        state.description.text.len()
    );
    // Generous, for unoptimized test builds; a release build is far below a millisecond.
    assert!(per_fold.as_millis() < 250, "fold took {per_fold:?}");
    let naive = naive::fold_ticket_dump(&id, &sim.all).unwrap();
    assert_eq!(canon(&naive), canon(&dump_ticket(&state)));
    let _ = dump(&fold(&sim.all));
}

/// The simulator's histories reach every rule worth testing: each conflict kind, explicit and
/// implicit resolutions, desc overlaps, lost claims, removes, and (in odd histories) two
/// changes of one replica with one HLC.
#[test]
fn histories_cover_the_rules() {
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;
    let mut runner = TestRunner::deterministic();
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for odd in [false, true] {
        for _ in 0..150 {
            let actions = history(odd).new_tree(&mut runner).unwrap().current();
            let mut sim = Sim::new(odd);
            sim.run(&actions);
            let state = fold(&sim.all);
            let mut bump = |k: String| *seen.entry(k).or_insert(0) += 1;
            for t in state.tickets.values() {
                for c in &t.conflicts {
                    bump(format!("conflict {}", c.kind.as_str()));
                    match &c.resolved_by {
                        None => {}
                        Some(op) => {
                            let explicit = sim.all.iter().any(|r| {
                                r.id == op.change
                                    && matches!(r.change.ops[op.index as usize], Op::Resolve { .. })
                            });
                            bump(format!(
                                "{} {}",
                                if explicit { "explicit" } else { "implicit" },
                                c.kind.as_str()
                            ));
                        }
                    }
                }
                if t.notes.iter().any(|n| n.kind == "revision") {
                    bump("revision note".into());
                }
                if !t.lost_claims.is_empty() {
                    bump("lost claim".into());
                }
                if t.claim.is_some() {
                    bump("holder".into());
                }
                if t.deleted() {
                    bump("deleted".into());
                }
            }
            let mut keys = BTreeSet::new();
            for r in &sim.all {
                if !keys.insert((r.change.replica.clone(), r.change.hlc)) {
                    bump("same replica and hlc".into());
                }
            }
            if state.project.asks.values().any(|a| a.answer.is_some()) {
                bump("answered ask".into());
            }
        }
    }
    eprintln!("coverage: {seen:#?}");
    for k in [
        "conflict field",
        "conflict desc",
        "conflict claim",
        "conflict delete",
        "conflict create",
        "explicit field",
        "implicit field",
        "implicit desc",
        "implicit delete",
        "implicit claim",
        "revision note",
        "lost claim",
        "holder",
        "deleted",
        "same replica and hlc",
        "answered ask",
    ] {
        assert!(seen.contains_key(k), "no history reached {k:?}: {seen:#?}");
    }
}

/// Writes simulator histories and their dumps to `$MATYAN_EXPORT_DIR`, for a differential
/// check with the Python reference implementation:
///
/// ```sh
/// MATYAN_EXPORT_DIR=/tmp/h cargo test -p matyan-core --test properties -- --ignored export
/// ```
///
/// Each file is `{"changes": [{"path", "text"}], "dump": <canonical dump text>}`.
#[test]
#[ignore]
fn export_histories_for_the_reference() {
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;
    let Some(dir) = std::env::var_os("MATYAN_EXPORT_DIR") else {
        eprintln!("MATYAN_EXPORT_DIR is not set");
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut runner = TestRunner::deterministic();
    for i in 0..400 {
        let odd = i % 2 == 1;
        let actions = history(odd).new_tree(&mut runner).unwrap().current();
        let mut sim = Sim::new(odd);
        sim.run(&actions);
        let changes: Vec<Value> = sim
            .all
            .iter()
            .map(|r| {
                let text = canon(&r.raw);
                json!({"path": matyan_core::validate::relative_path(r), "text": format!("{text}\n")})
            })
            .collect();
        let state = fold(&sim.all);
        let settings = matyan_core::query::Settings::from_project(&state.project);
        let mut queries = Vec::new();
        let end = sim
            .all
            .iter()
            .map(|r| r.change.hlc.wall_ms)
            .max()
            .unwrap_or(BASE_MS);
        for now_ms in [BASE_MS, end, end + 1_000_000] {
            for w in 0..4 {
                let actor = actor(w, 0).id();
                let next = matyan_core::query::next_ready(&state, &settings, now_ms, &actor);
                queries.push(json!({"q": "next", "now_ms": now_ms, "actor": actor,
                                    "expect": next.iter().map(|t| t.as_str()).collect::<Vec<_>>()}));
            }
        }
        queries.push(
            json!({"q": "inbox", "now_ms": end, "expect": matyan_core::dump::dump_inbox(
            &matyan_core::query::inbox(&state, &settings))}),
        );
        queries.push(
            json!({"q": "cycles", "expect": matyan_core::dump::dump_cycles(
            &matyan_core::query::cycles(&state))}),
        );
        let out = json!({"changes": changes, "dump": dump(&state), "queries": queries});
        std::fs::write(dir.join(format!("h{i:03}.json")), canon(&out)).unwrap();
    }
}
