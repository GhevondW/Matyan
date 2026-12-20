//! Derived at query time, not part of the fold (format.md sections 8.9 and 9): effective
//! settings, status categories, ready work, cycle conflicts and the inbox.
//!
//! Every function is pure. Where time matters it takes `now_ms` explicitly: validation and the
//! fold never read a clock, and neither does this module.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::fold::hashed_id;
use crate::ids::{self, OpId, TicketId};
use crate::state::{ConflictKind, OpOrderKey, ProjectState, State, TicketState};

// ------------------------------------------------------------- section 9

/// A status category (format.md section 9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Todo,
    Active,
    Blocked,
    Review,
    Done,
    Cancelled,
}

impl Category {
    pub const ALL: [Category; 6] = [
        Category::Todo,
        Category::Active,
        Category::Blocked,
        Category::Review,
        Category::Done,
        Category::Cancelled,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Category::Todo => "todo",
            Category::Active => "active",
            Category::Blocked => "blocked",
            Category::Review => "review",
            Category::Done => "done",
            Category::Cancelled => "cancelled",
        }
    }

    /// Done or cancelled: the work is over (a dependency on it is satisfied).
    pub fn is_closed(&self) -> bool {
        matches!(self, Category::Done | Category::Cancelled)
    }
}

impl fmt::Display for Category {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Category {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Category::ALL
            .into_iter()
            .find(|c| c.as_str() == s)
            .ok_or_else(|| format!("unknown status category {s:?}"))
    }
}

/// A status: its name and category.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusDef {
    pub name: String,
    pub category: Category,
}

/// The effective project settings: the well-known config keys of section 9, with defaults for
/// keys never set or set to `null`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub statuses: Vec<StatusDef>,
    pub default_status: String,
    pub human_only: Vec<String>,
    pub lease_s: u32,
    pub sync_before_claim: bool,
    pub context: Option<String>,
}

/// The default `lease_s`.
pub const DEFAULT_LEASE_S: u32 = 1800;

impl Default for Settings {
    fn default() -> Self {
        Settings {
            statuses: default_statuses(),
            default_status: "todo".into(),
            human_only: Vec::new(),
            lease_s: DEFAULT_LEASE_S,
            sync_before_claim: false,
            context: None,
        }
    }
}

/// The default statuses: one per category, named like it, except `in_progress` (active).
pub fn default_statuses() -> Vec<StatusDef> {
    [
        ("todo", Category::Todo),
        ("in_progress", Category::Active),
        ("blocked", Category::Blocked),
        ("review", Category::Review),
        ("done", Category::Done),
        ("cancelled", Category::Cancelled),
    ]
    .into_iter()
    .map(|(name, category)| StatusDef {
        name: name.into(),
        category,
    })
    .collect()
}

impl Settings {
    /// The effective settings of a project state. A value of the wrong shape (which validation
    /// rules out) counts as the default.
    pub fn from_project(project: &ProjectState) -> Self {
        let get = |key: &str| project.config(key).filter(|v| !v.is_null());
        let mut s = Settings::default();
        if let Some(list) = get("statuses").and_then(parse_statuses) {
            s.statuses = list;
        }
        if let Some(v) = get("default_status").and_then(Value::as_str) {
            s.default_status = v.to_string();
        }
        if let Some(list) = get("human_only").and_then(Value::as_array) {
            s.human_only = list
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
        }
        if let Some(n) = get("lease_s")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
        {
            s.lease_s = n;
        }
        if let Some(b) = get("sync_before_claim").and_then(Value::as_bool) {
            s.sync_before_claim = b;
        }
        s.context = get("context").and_then(Value::as_str).map(str::to_string);
        s
    }

    /// The category of a status; a status that isn't in `statuses` has category `todo`.
    pub fn category(&self, status: &str) -> Category {
        self.statuses
            .iter()
            .find(|s| s.name == status)
            .map_or(Category::Todo, |s| s.category)
    }

    /// Whether `status` is one of the project's statuses.
    pub fn is_known_status(&self, status: &str) -> bool {
        self.statuses.iter().any(|s| s.name == status)
    }

    /// Whether only a human may set `status`.
    pub fn is_human_only(&self, status: &str) -> bool {
        self.human_only.iter().any(|s| s == status)
    }

    /// A ticket's status: its `status` field, or `default_status` if it was never set.
    pub fn status_of<'t>(&'t self, ticket: &'t TicketState) -> &'t str {
        ticket.status().unwrap_or(&self.default_status)
    }

    /// The category of a ticket's status.
    pub fn category_of(&self, ticket: &TicketState) -> Category {
        self.category(self.status_of(ticket))
    }

    /// The first status of a category, if the project has one.
    pub fn first_status_in(&self, category: Category) -> Option<&str> {
        self.statuses
            .iter()
            .find(|s| s.category == category)
            .map(|s| s.name.as_str())
    }
}

fn parse_statuses(v: &Value) -> Option<Vec<StatusDef>> {
    v.as_array()?
        .iter()
        .map(|s| {
            let name = s.get("name")?.as_str().filter(|n| ids::is_name(n))?;
            let category = s.get("category")?.as_str()?.parse().ok()?;
            Some(StatusDef {
                name: name.to_string(),
                category,
            })
        })
        .collect()
}

// ------------------------------------------------------------- ready work

/// Whether a ticket is claimed right now (format.md 8.6): there is a holder and
/// `now_ms < expires_ms`.
pub fn claimed_now(ticket: &TicketState, now_ms: u64) -> bool {
    ticket.claimed_by_at(now_ms).is_some()
}

/// Whether a dependency is satisfied: it names an existing ticket that is deleted or in
/// category `done` or `cancelled` (a dependency on a ticket that doesn't exist blocks).
pub fn dep_satisfied(state: &State, settings: &Settings, dep: &str) -> bool {
    match TicketId::parse(dep)
        .ok()
        .and_then(|d| state.tickets.get(&d))
    {
        Some(t) if t.exists => t.deleted() || settings.category_of(t).is_closed(),
        _ => false,
    }
}

/// Whether every dependency of a ticket is satisfied.
pub fn deps_satisfied(state: &State, settings: &Settings, ticket: &TicketState) -> bool {
    ticket.deps().all(|d| dep_satisfied(state, settings, d))
}

/// Restricts ready work (`next` of mcp.md 5.1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadyFilter {
    /// Only tickets that have all these labels.
    pub labels: Vec<String>,
    /// Only tickets of this type.
    pub ticket_type: Option<String>,
}

impl ReadyFilter {
    pub fn matches(&self, ticket: &TicketState) -> bool {
        self.labels
            .iter()
            .all(|l| ticket.sets.get("labels").is_some_and(|s| s.contains(l)))
            && self
                .ticket_type
                .as_deref()
                .is_none_or(|t| ticket.ticket_type() == Some(t))
    }
}

/// Ready and stale work, best first, with the counts that explain an empty list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadyWork {
    /// Ready tickets (format.md 8.9), in order.
    pub ready: Vec<TicketId>,
    /// Stale work (mcp.md 5.1): tickets in category `active` with no valid claim and every
    /// dependency satisfied, ordered the same way.
    pub stale: Vec<TicketId>,
    /// Tickets that pass the filter, are not deleted and are in category `todo`.
    pub todo: usize,
    /// Of those, the ones with an unsatisfied dependency.
    pub waiting_on_deps: usize,
    /// Of those with satisfied dependencies, the ones claimed right now by someone else.
    pub held_by_others: usize,
    /// Tickets that pass the filter, are not deleted and are in category `review`.
    pub review: usize,
}

/// The ready tickets of format.md 8.9 for `actor` at `now_ms`, in order: not deleted; status
/// category `todo`; every dependency satisfied ([`dep_satisfied`]); not claimed right now by
/// someone else. Ordered by priority (none sorts after 4), then by the total order of the first
/// `create` op.
pub fn next_ready(state: &State, settings: &Settings, now_ms: u64, actor: &str) -> Vec<TicketId> {
    ready_work(state, settings, now_ms, actor, &ReadyFilter::default()).ready
}

/// Ready work and stale work (mcp.md 5.1) through a filter.
pub fn ready_work(
    state: &State,
    settings: &Settings,
    now_ms: u64,
    actor: &str,
    filter: &ReadyFilter,
) -> ReadyWork {
    let mut out = ReadyWork::default();
    let mut ready: Vec<&TicketState> = Vec::new();
    let mut stale: Vec<&TicketState> = Vec::new();
    for t in state.tickets.values() {
        if !t.exists || t.deleted() || !filter.matches(t) {
            continue;
        }
        match settings.category_of(t) {
            Category::Todo => {
                out.todo += 1;
                if !deps_satisfied(state, settings, t) {
                    out.waiting_on_deps += 1;
                } else if t.claimed_by_at(now_ms).is_some_and(|h| h != actor) {
                    out.held_by_others += 1;
                } else {
                    ready.push(t);
                }
            }
            Category::Active => {
                if !claimed_now(t, now_ms) && deps_satisfied(state, settings, t) {
                    stale.push(t);
                }
            }
            Category::Review => out.review += 1,
            _ => {}
        }
    }
    sort_work(&mut ready);
    sort_work(&mut stale);
    out.ready = ready.into_iter().map(|t| t.id.clone()).collect();
    out.stale = stale.into_iter().map(|t| t.id.clone()).collect();
    out
}

/// The order of ready work: priority (none sorts after 4), then the first `create`.
pub fn work_order_key(t: &TicketState) -> (i64, Option<OpOrderKey<'_>>) {
    (t.priority_value().unwrap_or(5), t.created_order_key())
}

fn sort_work(list: &mut [&TicketState]) {
    list.sort_by(|a, b| work_order_key(a).cmp(&work_order_key(b)));
}

// ------------------------------------------------------------------ cycles

/// A dependency cycle (format.md 8.9): a strongly connected component of the dependency graph
/// of existing, non-deleted tickets with two or more members, or one ticket that depends on
/// itself. It is never stored, and it is resolved once the cycle is gone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cycle {
    /// `cf-` and 12 hex characters.
    pub id: String,
    /// Sorted by byte value.
    pub members: Vec<TicketId>,
}

/// The ID of a cycle conflict: `cf-` and the first 12 hex characters of SHA-256 over the
/// canonical JSON of `["cycle", [member ticket IDs, sorted by byte value]]`.
pub fn cycle_id<S: AsRef<str>>(members: &[S]) -> String {
    let mut sorted: Vec<&str> = members.iter().map(AsRef::as_ref).collect();
    sorted.sort_unstable();
    hashed_id(&Value::Array(vec![
        Value::String("cycle".into()),
        Value::Array(
            sorted
                .into_iter()
                .map(|m| Value::String(m.into()))
                .collect(),
        ),
    ]))
}

/// The cycle conflicts, sorted by ID.
pub fn cycles(state: &State) -> Vec<Cycle> {
    let live: Vec<&TicketState> = state
        .tickets
        .values()
        .filter(|t| t.exists && !t.deleted())
        .collect();
    let index: HashMap<&str, usize> = live
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.as_str(), i))
        .collect();
    let graph: Vec<Vec<usize>> = live
        .iter()
        .map(|t| t.deps().filter_map(|d| index.get(d).copied()).collect())
        .collect();
    let mut out: Vec<Cycle> = strongly_connected(&graph)
        .into_iter()
        .filter(|comp| comp.len() > 1 || graph[comp[0]].contains(&comp[0]))
        .map(|comp| {
            let mut members: Vec<TicketId> = comp.iter().map(|&i| live[i].id.clone()).collect();
            members.sort();
            Cycle {
                id: cycle_id(&members),
                members,
            }
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Tarjan's algorithm, iterative: the strongly connected components of a graph.
fn strongly_connected(graph: &[Vec<usize>]) -> Vec<Vec<usize>> {
    const UNSEEN: usize = usize::MAX;
    let n = graph.len();
    let mut index = vec![UNSEEN; n];
    let mut low = vec![0; n];
    let mut on_stack = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    let mut comps: Vec<Vec<usize>> = Vec::new();
    let mut counter = 0;
    for root in 0..n {
        if index[root] != UNSEEN {
            continue;
        }
        let mut work: Vec<(usize, usize)> = vec![(root, 0)];
        while let Some((v, i)) = work.pop() {
            if i == 0 {
                index[v] = counter;
                low[v] = counter;
                counter += 1;
                stack.push(v);
                on_stack[v] = true;
            }
            if let Some(&w) = graph[v].get(i) {
                work.push((v, i + 1));
                if index[w] == UNSEEN {
                    work.push((w, 0));
                } else if on_stack[w] {
                    low[v] = low[v].min(index[w]);
                }
                continue;
            }
            if low[v] == index[v] {
                let mut comp = Vec::new();
                loop {
                    let w = stack.pop().expect("v is on the stack");
                    on_stack[w] = false;
                    comp.push(w);
                    if w == v {
                        break;
                    }
                }
                comps.push(comp);
            }
            if let Some(&(parent, _)) = work.last() {
                low[parent] = low[parent].min(low[v]);
            }
        }
    }
    comps
}

// ------------------------------------------------------------------- inbox

/// The inbox (format.md 8.9).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inbox {
    /// Unanswered asks, by HLC and then op ID (see [`inbox`]). That is not quite the total order
    /// of section 6, which the query vectors use.
    pub asks: Vec<OpId>,
    /// Unresolved conflicts except kind `claim`, of tickets that exist (deleted or not), and
    /// cycle conflicts; sorted by ID.
    pub conflicts: Vec<String>,
    /// Tickets in status category `review` that are not deleted, sorted by ID.
    pub review: Vec<TicketId>,
}

/// The inbox. It doesn't depend on time in version 1.
///
/// Asks are ordered by HLC, then op ID. The query vectors want the total order of section 6
/// (HLC, replica, change ID, op index), but the state does not keep an ask's replica, so two
/// asks with the same HLC from different replicas sort by change ID instead of by replica. That
/// is a known deviation (`tests/review_part2.rs`, ignored test): fixing it needs the replica in
/// `state::Ask` and in the index's `asks` table.
pub fn inbox(state: &State, settings: &Settings) -> Inbox {
    let mut asks: Vec<_> = state
        .project
        .asks
        .values()
        .filter(|a| a.answer.is_none())
        .collect();
    asks.sort_by(|a, b| (a.hlc, &a.id).cmp(&(b.hlc, &b.id)));
    let mut conflicts: BTreeSet<String> = BTreeSet::new();
    let mut review = Vec::new();
    for t in state.tickets.values().filter(|t| t.exists) {
        conflicts.extend(
            t.open_conflicts()
                .filter(|c| c.kind != ConflictKind::Claim)
                .map(|c| c.id.clone()),
        );
        if !t.deleted() && settings.category_of(t) == Category::Review {
            review.push(t.id.clone());
        }
    }
    conflicts.extend(cycles(state).into_iter().map(|c| c.id));
    Inbox {
        asks: asks.into_iter().map(|a| a.id.clone()).collect(),
        conflicts: conflicts.into_iter().collect(),
        review,
    }
}

/// Counts of tickets per status category (existing, not deleted), for summaries.
pub fn category_counts(state: &State, settings: &Settings) -> BTreeMap<Category, usize> {
    let mut out = BTreeMap::new();
    for t in state.tickets.values().filter(|t| t.exists && !t.deleted()) {
        *out.entry(settings.category_of(t)).or_insert(0) += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn settings_default_and_null() {
        let mut p = ProjectState::default();
        let s = Settings::from_project(&p);
        assert_eq!(s, Settings::default());
        assert_eq!(s.category("in_progress"), Category::Active);
        assert_eq!(s.category("nope"), Category::Todo);
        p.config.insert(
            "lease_s".into(),
            crate::state::FieldValue {
                value: json!(null),
                op: "0123456789abcdef0123456789abcdef/0".parse().unwrap(),
                hlc: crate::Hlc::new(0, 0),
                actor: "a/b".into(),
            },
        );
        assert_eq!(Settings::from_project(&p).lease_s, DEFAULT_LEASE_S);
    }

    #[test]
    fn tarjan_finds_components() {
        let g = vec![vec![1], vec![2], vec![0], vec![3], vec![]];
        let mut comps: Vec<Vec<usize>> = strongly_connected(&g)
            .into_iter()
            .map(|mut c| {
                c.sort();
                c
            })
            .collect();
        comps.sort();
        assert_eq!(comps, vec![vec![0, 1, 2], vec![3], vec![4]]);
    }

    #[test]
    fn cycle_ids() {
        assert_eq!(cycle_id(&["mt-0002", "mt-0001"]), "cf-90b025a1ac45");
        assert_eq!(cycle_id(&["mt-0006"]), "cf-57ae61807f37");
    }
}
