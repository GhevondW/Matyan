//! Dependency cycles (format.md section 8.9), from `matyan_core::query::cycles`, with their
//! members put in cycle order for output (`mt-a -> mt-b -> mt-a`), and the path search behind
//! `E_CYCLE`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use matyan_core::State;
use matyan_core::query;

/// One dependency cycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cycle {
    /// `cf-` and 12 hex characters over `["cycle", [sorted members]]`.
    pub id: String,
    /// The members in cycle order, starting at the smallest ID: each depends on the next, and
    /// the last on the first. This is a shortest cycle through the smallest member, so a
    /// component with more tickets than one cycle covers has tickets that are not listed here.
    pub members: Vec<String>,
    /// Every ticket of the strongly connected component (format.md 8.9), sorted: the tickets
    /// the conflict belongs to.
    pub component: Vec<String>,
}

impl Cycle {
    /// Whether `ticket` is in the cycle's component.
    pub fn involves(&self, ticket: &str) -> bool {
        self.component.iter().any(|m| m == ticket)
    }
}

/// Every cycle of the project, sorted by ID.
pub fn cycles(state: &State) -> Vec<Cycle> {
    query::cycles(state)
        .into_iter()
        .map(|c| {
            let set: BTreeSet<&str> = c.members.iter().map(|m| m.as_str()).collect();
            let mut graph: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
            for m in &c.members {
                let deps = state
                    .tickets
                    .get(m)
                    .map(|t| t.deps().filter(|d| set.contains(d)).collect())
                    .unwrap_or_default();
                graph.insert(m.as_str(), deps);
            }
            Cycle {
                id: c.id,
                members: cycle_order(&graph, &set),
                component: set.iter().map(|s| s.to_string()).collect(),
            }
        })
        .collect()
}

/// A shortest cycle through the component, starting at its smallest member.
fn cycle_order(graph: &BTreeMap<&str, Vec<&str>>, set: &BTreeSet<&str>) -> Vec<String> {
    let Some(&start) = set.iter().next() else {
        return Vec::new();
    };
    let mut prev: BTreeMap<&str, &str> = BTreeMap::new();
    let mut queue = VecDeque::from([start]);
    let mut seen: BTreeSet<&str> = BTreeSet::from([start]);
    while let Some(v) = queue.pop_front() {
        for &w in graph.get(v).into_iter().flatten() {
            if w == start {
                let mut path = vec![v];
                let mut cur = v;
                while cur != start {
                    cur = prev[cur];
                    path.push(cur);
                }
                path.reverse();
                return path.into_iter().map(str::to_string).collect();
            }
            if seen.insert(w) {
                prev.insert(w, v);
                queue.push_back(w);
            }
        }
    }
    set.iter().map(|s| s.to_string()).collect()
}

/// The path `from -> ... -> to` along dependency edges, if `to` is reachable from `from`.
pub fn path(edges: &[(String, String)], from: &str, to: &str) -> Option<Vec<String>> {
    let mut graph: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (a, b) in edges {
        graph.entry(a).or_default().push(b);
    }
    let mut prev: BTreeMap<&str, &str> = BTreeMap::new();
    let mut queue = VecDeque::from([from]);
    let mut seen: BTreeSet<&str> = BTreeSet::from([from]);
    while let Some(v) = queue.pop_front() {
        if v == to {
            let mut p = vec![v];
            let mut cur = v;
            while cur != from {
                cur = prev[cur];
                p.push(cur);
            }
            p.reverse();
            return Some(p.into_iter().map(str::to_string).collect());
        }
        for &w in graph.get(v).into_iter().flatten() {
            if seen.insert(w) {
                prev.insert(w, v);
                queue.push_back(w);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        let e = |a: &str, b: &str| (a.to_string(), b.to_string());
        let edges = vec![e("a", "b"), e("b", "c")];
        assert_eq!(path(&edges, "a", "c").unwrap(), vec!["a", "b", "c"]);
        assert!(path(&edges, "c", "a").is_none());
    }

    #[test]
    fn cycle_order_follows_edges() {
        let set: BTreeSet<&str> = ["mt-a", "mt-b", "mt-c"].into_iter().collect();
        let graph: BTreeMap<&str, Vec<&str>> = [
            ("mt-a", vec!["mt-c"]),
            ("mt-c", vec!["mt-b"]),
            ("mt-b", vec!["mt-a"]),
        ]
        .into_iter()
        .collect();
        assert_eq!(cycle_order(&graph, &set), vec!["mt-a", "mt-c", "mt-b"]);
    }

    /// One conflict per strongly connected component (format.md 8.9): a ticket of the
    /// component that the displayed shortest cycle leaves out still belongs to it.
    #[test]
    fn a_cycle_keeps_its_whole_component() {
        use matyan_core::validate::encode_valid;
        use matyan_core::{Actor, ActorKind, Change, Hlc, Op, ReplicaId, TicketId};

        let [a, b, c] = ["mt-aaaa1", "mt-aaaa2", "mt-aaaa3"].map(|s| TicketId::parse(s).unwrap());
        let mut ops: Vec<Op> = [&a, &b, &c]
            .into_iter()
            .map(|t| Op::Create { ticket: t.clone() })
            .collect();
        // a <-> b <-> c: the shortest cycle through a is a -> b -> a.
        for (from, to) in [(&a, &b), (&b, &a), (&b, &c), (&c, &b)] {
            ops.push(Op::Add {
                ticket: from.clone(),
                field: "deps".into(),
                value: to.to_string(),
            });
        }
        let change = Change {
            v: 1,
            hlc: Hlc::new(1_766_188_800_000, 0),
            replica: ReplicaId::parse("r0001").unwrap(),
            actor: Actor {
                kind: ActorKind::Human,
                name: "alice".into(),
                machine: "laptop".into(),
                model: None,
                session: None,
                extra: BTreeMap::new(),
            },
            seen: BTreeMap::new(),
            ops,
            extra: BTreeMap::new(),
        };
        let (_, _, record) = encode_valid(&change).unwrap();
        let state = matyan_core::fold::fold(&[record]);
        let all = cycles(&state);
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].members, vec!["mt-aaaa1", "mt-aaaa2"]);
        assert_eq!(all[0].component, vec!["mt-aaaa1", "mt-aaaa2", "mt-aaaa3"]);
        assert!([&a, &b, &c].iter().all(|t| all[0].involves(t.as_str())));
        assert!(!all[0].involves("mt-aaaa4"));
    }
}
