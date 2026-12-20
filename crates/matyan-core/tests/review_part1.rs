//! Regressions of the review of the core model (canonical JSON, IDs, HLC, changes, validation and
//! the dump), through the public API.

use std::collections::BTreeMap;

use matyan_core::dump::dump_text;
use matyan_core::fold::fold;
use matyan_core::hlc::MAX_WALL_MS;
use matyan_core::validate::{decode_change_value, encode_valid, validate_change};
use matyan_core::{Actor, ActorKind, Change, ConflictKind, Hlc, InvalidReason, Op, TicketId};
use serde_json::{Value, json};

fn ticket() -> TicketId {
    "mt-7f3k9".parse().unwrap()
}

fn change(replica: &str, hlc: &str, ops: Vec<Op>) -> Change {
    Change {
        v: 1,
        hlc: hlc.parse().unwrap(),
        replica: replica.parse().unwrap(),
        actor: Actor {
            kind: ActorKind::Agent,
            name: "claude-code".into(),
            machine: "laptop".into(),
            model: None,
            session: None,
            extra: BTreeMap::new(),
        },
        seen: BTreeMap::new(),
        ops,
        extra: BTreeMap::new(),
    }
}

fn set_estimate(value: Value) -> Op {
    Op::Set {
        ticket: ticket(),
        field: "estimate".into(),
        value,
    }
}

/// `n` arrays around `inner`.
fn nested(n: usize, inner: Value) -> Value {
    (0..n).fold(inner, |v, _| json!([v]))
}

/// The engine checks ops with `validate_change` before it takes the write lock, and writes with
/// `encode_valid` under it: the two must refuse the same changes, for the same reason.
#[test]
fn validate_change_refuses_what_encode_valid_refuses() {
    let base = || change("k3m9x2q7pa", "2026-12-20T00:01:12.004Z/0", vec![]);
    let with_value = |v: Value| {
        let mut c = base();
        c.ops = vec![Op::Create { ticket: ticket() }, set_estimate(v)];
        c
    };
    let mut cases: Vec<(&str, Change)> = vec![
        ("float", with_value(json!(0.5))),
        ("2^53", with_value(json!(9_007_199_254_740_992_i64))),
        ("u64::MAX", with_value(json!(u64::MAX))),
        ("non-ASCII key", with_value(json!({"ключ": 1}))),
        // ops (2) > op (3) > value: 62 arrays put the innermost one at depth 65.
        ("too deep", with_value(nested(62, json!(1)))),
        ("at the depth limit", with_value(nested(61, json!(1)))),
        ("plain", with_value(json!({"h": 3}))),
    ];
    let mut extra_key = with_value(json!(1));
    extra_key.actor.extra.insert("é".into(), json!(1));
    cases.push(("non-ASCII actor key", extra_key));
    let mut late = with_value(json!(1));
    late.hlc = Hlc::new(MAX_WALL_MS + 1, 0);
    cases.push(("hlc after 9999", late));
    let mut late_seen = with_value(json!(1));
    late_seen.hlc = Hlc::new(MAX_WALL_MS, 7);
    late_seen
        .seen
        .insert("z81rt5c0vb".parse().unwrap(), Hlc::new(MAX_WALL_MS + 1, 0));
    cases.push(("seen after 9999", late_seen));

    for (name, c) in &cases {
        let checked = validate_change(c).map_err(|e| (e.reason, e.detail_code, e.at));
        let encoded = encode_valid(c)
            .map(|_| ())
            .map_err(|e| (e.reason, e.detail_code, e.at));
        assert_eq!(checked, encoded, "{name}");
        let valid = matches!(*name, "at the depth limit" | "plain");
        assert_eq!(checked.is_ok(), valid, "{name}: {checked:?}");
    }
}

/// A conflict candidate's value sits four levels deeper in the dump than in its change.
#[test]
fn a_conflict_candidate_at_the_nesting_limit_dumps() {
    let a = change(
        "aaaa1111",
        "2026-12-20T00:00:00.000Z/0",
        vec![
            Op::Create { ticket: ticket() },
            set_estimate(nested(61, json!(1))),
        ],
    );
    // b did not see a: the two sets are concurrent, so the fold records a field conflict.
    let b = change(
        "bbbb2222",
        "2026-12-20T00:00:01.000Z/0",
        vec![set_estimate(nested(61, json!(2)))],
    );
    let records: Vec<_> = [a, b].iter().map(|c| encode_valid(c).unwrap().2).collect();
    let state = fold(&records);
    let t = &state.tickets[&ticket()];
    assert_eq!(t.conflicts.len(), 1);
    assert_eq!(t.conflicts[0].kind, ConflictKind::Field);

    let text = dump_text(&state);
    for inner in ["1", "2"] {
        let value = format!("{}{inner}{}", "[".repeat(61), "]".repeat(61));
        assert!(text.contains(&value), "the dump keeps candidate {inner}");
    }
}

/// The index reads stored changes back with `serde_json`, which keeps integers above
/// `i64::MAX`: a `v` like that is an unsupported version, not a panic.
#[test]
fn a_huge_version_read_by_serde_json_is_unsupported() {
    let c = change(
        "k3m9x2q7pa",
        "2026-12-20T00:01:12.004Z/0",
        vec![Op::Create { ticket: ticket() }],
    );
    let text = c
        .to_value()
        .to_string()
        .replace("\"v\":1", "\"v\":18446744073709551615");
    let raw: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(raw["v"].as_u64(), Some(u64::MAX));
    let e = decode_change_value(&raw).unwrap_err();
    assert_eq!(
        (e.reason, e.at.as_deref()),
        (InvalidReason::UnsupportedVersion, Some("/v"))
    );
}
