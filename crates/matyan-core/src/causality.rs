//! Order and causality (format.md section 6).
//!
//! These are the definitions, on whole change records. The fold uses an indexed form of the
//! same rules (`crate::fold`), which is faster but must agree with these.

use std::cmp::Ordering;

use crate::model::ChangeRecord;

/// The total order of changes: by `hlc`, then `replica` (bytes), then change ID (bytes).
pub fn cmp_changes(a: &ChangeRecord, b: &ChangeRecord) -> Ordering {
    a.order_key().cmp(&b.order_key())
}

/// Sorts changes into total order.
pub fn sort_changes(changes: &mut [&ChangeRecord]) {
    changes.sort_by(|a, b| cmp_changes(a, b));
}

/// Change `b` saw change `a` (`a` ≠ `b`): they have the same replica and `a`'s HLC is less than
/// `b`'s, or `b.seen[a.replica]` exists and `a`'s HLC is less than or equal to it.
///
/// A change that saw another always sorts after it in the total order: the `seen` values of a
/// valid change are less than its own HLC.
pub fn saw(b: &ChangeRecord, a: &ChangeRecord) -> bool {
    if a.id == b.id {
        return false;
    }
    if a.change.replica == b.change.replica {
        return a.change.hlc < b.change.hlc;
    }
    b.change
        .seen
        .get(&a.change.replica)
        .is_some_and(|s| a.change.hlc <= *s)
}

/// Neither change saw the other.
pub fn concurrent(a: &ChangeRecord, b: &ChangeRecord) -> bool {
    !saw(a, b) && !saw(b, a)
}

/// Op `y` (op index `yi` of change `y`) observed op `x` (index `xi` of change `x`): `y`'s
/// change saw `x`'s change, or both are in the same change and `y` comes later in the array.
pub fn observed(y: &ChangeRecord, yi: usize, x: &ChangeRecord, xi: usize) -> bool {
    if y.id == x.id { yi > xi } else { saw(y, x) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Actor, ActorKind, Change, Op};
    use crate::validate::encode_valid;
    use std::collections::BTreeMap;

    fn rec(replica: &str, hlc: &str, seen: &[(&str, &str)]) -> ChangeRecord {
        let change = Change {
            v: 1,
            hlc: hlc.parse().unwrap(),
            replica: replica.parse().unwrap(),
            actor: Actor {
                kind: ActorKind::Human,
                name: "sam".into(),
                machine: "laptop".into(),
                model: None,
                session: None,
                extra: BTreeMap::new(),
            },
            seen: seen
                .iter()
                .map(|(r, h)| (r.parse().unwrap(), h.parse().unwrap()))
                .collect(),
            ops: vec![Op::Create {
                ticket: "mt-0001".parse().unwrap(),
            }],
            extra: BTreeMap::new(),
        };
        encode_valid(&change).unwrap().2
    }

    #[test]
    fn saw_follows_section_6() {
        let a1 = rec("alpha", "2026-12-20T00:00:00.000Z/0", &[]);
        let a2 = rec("alpha", "2026-12-20T00:00:01.000Z/0", &[]);
        let b1 = rec("bravo", "2026-12-20T00:00:02.000Z/0", &[]);
        let b2 = rec(
            "bravo",
            "2026-12-20T00:00:03.000Z/0",
            &[("alpha", "2026-12-20T00:00:00.000Z/0")],
        );
        assert!(saw(&a2, &a1));
        assert!(!saw(&a1, &a2));
        assert!(!saw(&a1, &a1));
        assert!(saw(&b2, &a1));
        assert!(!saw(&b2, &a2));
        assert!(concurrent(&b1, &a1));
        assert!(concurrent(&b2, &a2));
        assert!(observed(&a1, 1, &a1, 0));
        assert!(!observed(&a1, 0, &a1, 0));
        let mut all = vec![&b2, &a2, &b1, &a1];
        sort_changes(&mut all);
        assert_eq!(all, vec![&a1, &a2, &b1, &b2]);
    }
}
