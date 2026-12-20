//! Regression tests from the review of the core fold and queries (fold, merge3, causality,
//! state, query).

use std::collections::BTreeMap;

use matyan_core::fold::fold;
use matyan_core::query::{Settings, inbox};
use matyan_core::validate::encode_valid;
use matyan_core::{Actor, ActorKind, Change, ChangeRecord, Hlc, Op};

const BASE_MS: u64 = 1_797_724_800_000; // 2026-12-20T00:00:00.000Z

fn ask_change(replica: &str, hlc: Hlc, question: &str) -> ChangeRecord {
    let c = Change {
        v: 1,
        hlc,
        replica: replica.parse().unwrap(),
        actor: Actor {
            kind: ActorKind::Agent,
            name: "claude-code".into(),
            machine: replica.into(),
            model: None,
            session: None,
            extra: BTreeMap::new(),
        },
        seen: BTreeMap::new(),
        ops: vec![Op::Ask {
            question: question.into(),
            options: Vec::new(),
            ticket: None,
        }],
        extra: BTreeMap::new(),
    };
    encode_valid(&c).unwrap().2
}

/// The inbox lists unanswered asks in the total order of section 6 (testvectors/README.md,
/// `query/`): by HLC, then replica, then change ID. Two asks with one HLC from different
/// replicas must sort by replica even when the change IDs sort the other way.
///
/// Ignored until the fix lands: `state::Ask` keeps no replica (and neither does the index's
/// `asks` table), so `query::inbox` sorts such asks by change ID. See the review report.
#[test]
#[ignore = "needs the ask's replica in state::Ask and in matyan-index's asks table"]
fn inbox_asks_with_one_hlc_sort_by_replica() {
    let hlc = Hlc::new(BASE_MS, 0);
    // Find questions for which bravo's change ID sorts before alpha's.
    let (alpha, bravo) = (0..100)
        .map(|i| {
            (
                ask_change("alpha", hlc, &format!("alpha question {i}?")),
                ask_change("bravo", hlc, "bravo question?"),
            )
        })
        .find(|(a, b)| b.id < a.id)
        .expect("some pair has bravo's change ID first");
    let state = fold(&[bravo.clone(), alpha.clone()]);
    let got = inbox(&state, &Settings::from_project(&state.project)).asks;
    let want: Vec<String> = [&alpha, &bravo]
        .iter()
        .map(|r| format!("{}/0", r.id))
        .collect();
    assert_eq!(
        got.iter().map(|o| o.to_string()).collect::<Vec<_>>(),
        want,
        "alpha < bravo in total order"
    );
}
