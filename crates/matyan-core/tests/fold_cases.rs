//! Hand-built histories for fold rules whose effect random histories rarely show.

mod common;
mod naive;

use std::collections::BTreeMap;

use common::canon;
use matyan_core::dump::dump_ticket;
use matyan_core::fold::fold_ticket;
use matyan_core::validate::encode_valid;
use matyan_core::{Actor, ActorKind, Change, ChangeRecord, Hlc, Op, TicketId};

const BASE_MS: u64 = 1_797_724_800_000;

fn t() -> TicketId {
    "mt-0001".parse().unwrap()
}

fn change(
    replica: &str,
    ms: u64,
    counter: u32,
    seen: &[(&str, Hlc)],
    ops: Vec<Op>,
) -> ChangeRecord {
    let c = Change {
        v: 1,
        hlc: Hlc::new(BASE_MS + ms, counter),
        replica: replica.parse().unwrap(),
        actor: Actor {
            kind: ActorKind::Agent,
            name: "claude-code".into(),
            machine: replica.into(),
            model: None,
            session: None,
            extra: BTreeMap::new(),
        },
        seen: seen.iter().map(|(r, h)| (r.parse().unwrap(), *h)).collect(),
        ops,
        extra: BTreeMap::new(),
    };
    encode_valid(&c).unwrap().2
}

fn desc(base: Option<&ChangeRecord>, text: &str) -> Op {
    Op::Desc {
        ticket: t(),
        base: base.map(|b| b.id.clone()),
        text: text.into(),
    }
}

fn h(ms: u64, counter: u32) -> Hlc {
    Hlc::new(BASE_MS + ms, counter)
}

fn check(changes: &[ChangeRecord]) -> matyan_core::TicketState {
    let st = fold_ticket(&t(), changes);
    let naive = naive::fold_ticket_dump(&t(), changes).unwrap();
    assert_eq!(canon(&dump_ticket(&st)), canon(&naive));
    st
}

/// A version text is the fold of the change's whole past (8.5), not the version of the latest
/// change in it. Here d3 saw two concurrent edits but its writer edited the text of d0 (a stale
/// session); d3's version holds both edits and d3's. d4, based on d3, deletes the line `x` that
/// came from the concurrent branch: that deletion must stick. With d3's version taken from d2
/// alone (no `x`), merge3 would see `x` as added by the current text and keep it.
#[test]
fn version_text_of_a_merge_point() {
    let d0 = change(
        "xray",
        0,
        0,
        &[],
        vec![Op::Create { ticket: t() }, desc(None, "a\nb\nc\n")],
    );
    let d1 = change("xray", 1000, 0, &[], vec![desc(Some(&d0), "a\nb\nc\nx\n")]);
    let d2 = change(
        "yank",
        2000,
        0,
        &[("xray", h(0, 0))],
        vec![desc(Some(&d0), "y\na\nb\nc\n")],
    );
    let d3 = change(
        "zulu",
        3000,
        0,
        &[("xray", h(1000, 0)), ("yank", h(2000, 0))],
        vec![desc(Some(&d0), "a\nB\nc\n")],
    );
    let d4 = change(
        "zulu",
        4000,
        0,
        &[("xray", h(1000, 0)), ("yank", h(2000, 0))],
        vec![desc(Some(&d3), "y\na\nB\nc\n")],
    );
    let st = check(&[d0, d1, d2, d3, d4.clone()]);
    assert_eq!(st.description.text, "y\na\nB\nc\n");
    assert_eq!(st.description.head, Some(d4.id));
}

/// Two writers with one replica ID wrote changes with the same HLC. A change that saw that HLC
/// saw both; each saw neither.
#[test]
fn twins_with_one_hlc() {
    let d0 = change(
        "xray",
        0,
        0,
        &[],
        vec![Op::Create { ticket: t() }, desc(None, "a\nb\n")],
    );
    let a = change("xray", 1000, 0, &[], vec![desc(Some(&d0), "a\nb\nA\n")]);
    let b = change("xray", 1000, 0, &[], vec![desc(Some(&d0), "B\na\nb\n")]);
    let (first, second): (&ChangeRecord, &ChangeRecord) =
        if a.id < b.id { (&a, &b) } else { (&b, &a) };
    let c = change(
        "yank",
        2000,
        0,
        &[("xray", h(1000, 0))],
        vec![desc(Some(second), "B\na\nb\nA\nC\n")],
    );
    let d = change(
        "yank",
        3000,
        0,
        &[("xray", h(1000, 0))],
        vec![desc(Some(first), "a\nb\n")],
    );
    let st = check(&[d0.clone(), a.clone(), b.clone(), c.clone(), d.clone()]);
    // `second` didn't see `first`, so its version text is its own text, without `first`'s
    // line. When that is `b`'s text, `c` (which adds `A` and `C` to it) overlaps with the `A`
    // line the fold had merged in from `a`; when it is `a`'s text, `c` merges cleanly.
    assert!(matyan_core::causality::concurrent(&a, &b));
    let overlapped = st.notes.iter().any(|n| n.id == format!("rev:{}", c.id));
    assert_eq!(overlapped, second.id == b.id);
    assert_eq!(st.description.head, Some(d.id.clone()));
}
