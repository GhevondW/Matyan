//! List filters, ready work, search, dependencies, conflicts, the inbox, notes and counts.

mod common;

use std::collections::BTreeSet;

use common::*;
use matyan_core::{ConflictKind, Note, TicketState};
use matyan_index::{
    Category, ClaimFilter, ConflictQuery, Index, ListQuery, NoteQuery, ReadyQuery, Sort,
    TicketSummary,
};
use serde_json::json;
use tempfile::TempDir;

const NOW: u64 = T0 + 1_000_000;

fn ids(list: &[TicketSummary]) -> Vec<&str> {
    list.iter().map(|s| s.id.as_str()).collect()
}

fn put(index: &Index, states: Vec<TicketState>) {
    index
        .write(|ix| {
            for s in &states {
                ix.put_ticket(s)?;
            }
            Ok::<_, matyan_index::IndexError>(())
        })
        .unwrap();
}

/// A small board:
/// - aaaa todo p1, labels core, assignee alice, claimed by agent#1 until NOW+1
/// - bbbb todo p0, depends on aaaa (not done) → blocked
/// - cccc todo p2, depends on dddd (done)
/// - dddd done p2
/// - eeee todo p2, depends on ffff (deleted)
/// - ffff deleted
/// - gggg todo p3, depends on an unknown ticket
/// - hhhh in_progress p1, label core, type bug, claim expired
/// - jjjj review p2, open conflict
/// - kkkk uncreated (ops but no create)
fn board() -> (TempDir, Index) {
    let (dir, index) = open_temp();
    let mut k = TicketState::new(tid("mt-kkkk"));
    k = with_field(k, "status", json!("todo"));
    let mut j = ticket("mt-jjjj", "Review the fold", "review", 2, 9);
    j.conflicts = vec![conflict(
        "cf-0000000000a1",
        "mt-jjjj",
        ConflictKind::Field,
        false,
    )];
    put(
        &index,
        vec![
            with_claim(
                with_field(
                    with_set(
                        ticket("mt-aaaa", "Index schema", "todo", 1, 1),
                        "labels",
                        &["core"],
                    ),
                    "assignee",
                    json!("alice"),
                ),
                "laptop/agent#1",
                NOW + 1,
            ),
            with_set(
                ticket("mt-bbbb", "Engine", "todo", 0, 2),
                "deps",
                &["mt-aaaa"],
            ),
            with_set(ticket("mt-cccc", "CLI", "todo", 2, 3), "deps", &["mt-dddd"]),
            ticket("mt-dddd", "Core types", "done", 2, 4),
            with_set(ticket("mt-eeee", "MCP", "todo", 2, 5), "deps", &["mt-ffff"]),
            with_field(
                ticket("mt-ffff", "Dropped", "todo", 2, 6),
                "deleted",
                json!(true),
            ),
            with_set(
                ticket("mt-gggg", "Later", "todo", 3, 7),
                "deps",
                &["mt-zzzz"],
            ),
            with_claim(
                with_field(
                    with_set(
                        ticket("mt-hhhh", "Fix lease bug", "in_progress", 1, 8),
                        "labels",
                        &["core"],
                    ),
                    "type",
                    json!("bug"),
                ),
                "desk/bob",
                NOW,
            ),
            j,
            k,
        ],
    );
    (dir, index)
}

fn list(index: &Index, q: ListQuery) -> Vec<String> {
    ids(&index.list(&q).unwrap())
        .into_iter()
        .map(String::from)
        .collect()
}

#[test]
fn list_defaults_and_sorting() {
    let (_dir, index) = board();
    // Existing, non-deleted, by priority then created.
    assert_eq!(
        list(&index, ListQuery::default()),
        [
            "mt-bbbb", "mt-aaaa", "mt-hhhh", "mt-cccc", "mt-dddd", "mt-eeee", "mt-jjjj", "mt-gggg"
        ]
    );
    assert_eq!(
        list(
            &index,
            ListQuery {
                include_deleted: true,
                include_uncreated: true,
                sort: Sort::Id,
                ..ListQuery::default()
            }
        ),
        [
            "mt-aaaa", "mt-bbbb", "mt-cccc", "mt-dddd", "mt-eeee", "mt-ffff", "mt-gggg", "mt-hhhh",
            "mt-jjjj", "mt-kkkk"
        ]
    );
    assert_eq!(
        list(
            &index,
            ListQuery {
                sort: Sort::Created,
                limit: Some(3),
                offset: 1,
                ..ListQuery::default()
            }
        ),
        ["mt-bbbb", "mt-cccc", "mt-dddd"]
    );
    let updated = list(
        &index,
        ListQuery {
            sort: Sort::UpdatedDesc,
            limit: Some(2),
            ..ListQuery::default()
        },
    );
    assert_eq!(updated, ["mt-jjjj", "mt-hhhh"]);
}

#[test]
fn list_filters() {
    let (_dir, index) = board();
    let q = ListQuery::default;
    assert_eq!(
        list(
            &index,
            ListQuery {
                statuses: Some(BTreeSet::from([
                    "in_progress".to_string(),
                    "review".to_string()
                ])),
                ..q()
            }
        ),
        ["mt-hhhh", "mt-jjjj"]
    );
    assert_eq!(
        list(
            &index,
            ListQuery {
                categories: Some(BTreeSet::from([Category::Done, Category::Review])),
                ..q()
            }
        ),
        ["mt-dddd", "mt-jjjj"]
    );
    assert_eq!(
        list(
            &index,
            ListQuery {
                label: Some("core".into()),
                ..q()
            }
        ),
        ["mt-aaaa", "mt-hhhh"]
    );
    assert_eq!(
        list(
            &index,
            ListQuery {
                assignee: Some("alice".into()),
                ..q()
            }
        ),
        ["mt-aaaa"]
    );
    assert_eq!(
        list(
            &index,
            ListQuery {
                ticket_type: Some("bug".into()),
                ..q()
            }
        ),
        ["mt-hhhh"]
    );
    assert_eq!(
        list(
            &index,
            ListQuery {
                with_open_conflicts: true,
                ..q()
            }
        ),
        ["mt-jjjj"]
    );
    assert_eq!(
        list(
            &index,
            ListQuery {
                ids: Some(vec![tid("mt-gggg"), tid("mt-ffff"), tid("mt-aaaa")]),
                ..q()
            }
        ),
        ["mt-aaaa", "mt-gggg"],
        "deleted excluded even when asked by ID"
    );
    assert_eq!(
        list(
            &index,
            ListQuery {
                deps_done: true,
                categories: Some(BTreeSet::from([Category::Todo])),
                ..q()
            }
        ),
        ["mt-aaaa", "mt-cccc", "mt-eeee"]
    );
    assert_eq!(
        list(
            &index,
            ListQuery {
                text: Some("lease".into()),
                ..q()
            }
        ),
        ["mt-hhhh"]
    );
    assert!(
        list(
            &index,
            ListQuery {
                text: Some("?!".into()),
                ..q()
            }
        )
        .is_empty()
    );
    let seq = index.version().unwrap().seq;
    assert!(
        list(
            &index,
            ListQuery {
                changed_since: Some(seq),
                ..q()
            }
        )
        .is_empty()
    );
    index
        .put_ticket(&ticket("mt-mmmm", "New", "todo", 2, 20))
        .unwrap();
    assert_eq!(
        list(
            &index,
            ListQuery {
                changed_since: Some(seq),
                ..q()
            }
        ),
        ["mt-mmmm"]
    );
}

#[test]
fn claim_filters_are_judged_at_now() {
    let (_dir, index) = board();
    let at = |now_ms, claim| {
        list(
            &index,
            ListQuery {
                claim,
                now_ms,
                ..ListQuery::default()
            },
        )
    };
    // At NOW: aaaa's claim holds (until NOW+1), hhhh's has just ended (until NOW).
    assert_eq!(at(NOW, ClaimFilter::Claimed), ["mt-aaaa"]);
    assert_eq!(at(NOW - 1, ClaimFilter::Claimed), ["mt-aaaa", "mt-hhhh"]);
    assert_eq!(at(NOW + 1, ClaimFilter::Claimed), Vec::<String>::new());
    assert_eq!(
        at(NOW, ClaimFilter::By("laptop/agent#1".into())),
        ["mt-aaaa"]
    );
    assert!(at(NOW, ClaimFilter::By("desk/bob".into())).is_empty());
    assert!(!at(NOW, ClaimFilter::Unclaimed).contains(&"mt-aaaa".to_string()));
    assert!(at(NOW, ClaimFilter::Unclaimed).contains(&"mt-hhhh".to_string()));
    assert!(
        at(NOW, ClaimFilter::AvailableTo("laptop/agent#1".into())).contains(&"mt-aaaa".to_string())
    );
    assert!(!at(NOW, ClaimFilter::AvailableTo("desk/bob".into())).contains(&"mt-aaaa".to_string()));

    let sum = index.summary(&tid("mt-aaaa")).unwrap().unwrap();
    assert_eq!(
        sum.claimed_by_at(NOW, Default::default()),
        Some("laptop/agent#1")
    );
    assert_eq!(sum.claimed_by_at(NOW + 1, Default::default()), None);
}

#[test]
fn ready_work_follows_format_8_9() {
    let (_dir, index) = board();
    let ready = |actor: Option<&str>| {
        ids(&index
            .ready(&ReadyQuery {
                actor: actor.map(String::from),
                now_ms: NOW,
                ..ReadyQuery::default()
            })
            .unwrap())
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>()
    };
    // bbbb: dep not done; gggg: unknown dep; ffff deleted; hhhh/jjjj not todo; kkkk uncreated.
    assert_eq!(
        ready(None),
        ["mt-cccc", "mt-eeee"],
        "aaaa is claimed by someone"
    );
    assert_eq!(
        ready(Some("laptop/agent#1")),
        ["mt-aaaa", "mt-cccc", "mt-eeee"]
    );
    // Once aaaa is done, bbbb (priority 0) comes first.
    put(
        &index,
        vec![ticket("mt-aaaa", "Index schema", "done", 1, 1)],
    );
    assert_eq!(ready(None), ["mt-bbbb", "mt-cccc", "mt-eeee"]);
    let limited = index
        .ready(&ReadyQuery {
            now_ms: NOW,
            limit: Some(1),
            ..ReadyQuery::default()
        })
        .unwrap();
    assert_eq!(ids(&limited), ["mt-bbbb"]);
}

#[test]
fn reverse_deps_and_the_dependency_graph() {
    let (_dir, index) = board();
    put(
        &index,
        vec![
            with_set(
                ticket("mt-mmmm", "Also needs core", "todo", 2, 30),
                "deps",
                &["mt-dddd"],
            ),
            with_field(
                with_set(
                    ticket("mt-nnnn", "Gone", "todo", 2, 31),
                    "deps",
                    &["mt-dddd"],
                ),
                "deleted",
                json!(true),
            ),
        ],
    );
    assert_eq!(
        index.dependents(&tid("mt-dddd")).unwrap(),
        vec![tid("mt-cccc"), tid("mt-mmmm")]
    );
    assert!(index.dependents(&tid("mt-bbbb")).unwrap().is_empty());
    // Edges only between existing, non-deleted tickets: eeee→ffff (deleted) and gggg→zzzz
    // (unknown) are left out.
    let pair = |a: &str, b: &str| (tid(a), tid(b));
    assert_eq!(
        index.dep_edges().unwrap(),
        vec![
            pair("mt-bbbb", "mt-aaaa"),
            pair("mt-cccc", "mt-dddd"),
            pair("mt-mmmm", "mt-dddd"),
        ]
    );
}

#[test]
fn search_ranks_and_matches_prefixes_and_diacritics() {
    let (_dir, index) = open_temp();
    let mut in_note = ticket("mt-aaaa", "Write the engine", "todo", 2, 1);
    in_note.notes.push(Note {
        id: op_id(1, 1).to_string(),
        hlc: hlc(2, 0),
        actor: "a/b".into(),
        kind: "comment".into(),
        body: "Remember the lease rules.".into(),
    });
    let mut in_desc = ticket("mt-bbbb", "Lease expiry", "todo", 2, 2);
    in_desc.description.text = "Leases are judged in HLC time.".into();
    let accents = with_set(
        ticket("mt-cccc", "Café menu", "todo", 2, 3),
        "labels",
        &["ui"],
    );
    let deleted = with_field(
        ticket("mt-dddd", "Lease cleanup", "todo", 2, 4),
        "deleted",
        json!(true),
    );
    put(&index, vec![in_note, in_desc, accents, deleted]);

    let hits = index.search("lease", 10).unwrap();
    let found: Vec<&str> = hits.iter().map(|h| h.ticket.id.as_str()).collect();
    assert_eq!(
        found,
        ["mt-bbbb", "mt-aaaa"],
        "title beats note; deleted excluded"
    );
    assert!(hits[0].score > hits[1].score);
    assert!(hits[1].snippet.contains("[lease]"), "{}", hits[1].snippet);

    assert_eq!(
        ids_of(&index, "leas"),
        ["mt-bbbb", "mt-aaaa"],
        "prefix match"
    );
    assert_eq!(ids_of(&index, "cafe"), ["mt-cccc"], "diacritics removed");
    assert_eq!(ids_of(&index, "ui"), ["mt-cccc"], "labels are searchable");
    assert_eq!(
        ids_of(&index, "lease engine"),
        ["mt-aaaa"],
        "all words must match"
    );
    assert_eq!(
        ids_of(&index, "lease nonexistentword"),
        ["mt-bbbb", "mt-aaaa"],
        "falls back to any word"
    );
    assert!(ids_of(&index, "  ").is_empty());
    assert!(ids_of(&index, "\"").is_empty());
    assert_eq!(index.search("lease", 1).unwrap().len(), 1);
}

fn ids_of(index: &Index, text: &str) -> Vec<String> {
    index
        .search(text, 10)
        .unwrap()
        .into_iter()
        .map(|h| h.ticket.id.to_string())
        .collect()
}

#[test]
fn conflicts_and_the_inbox() {
    let (_dir, index) = board();
    let mut a = ticket("mt-mmmm", "Two edits", "todo", 2, 40);
    a.conflicts = vec![
        conflict("cf-0000000000b1", "mt-mmmm", ConflictKind::Claim, false),
        conflict("cf-0000000000b2", "mt-mmmm", ConflictKind::Desc, true),
        conflict("cf-0000000000b3", "mt-mmmm", ConflictKind::Delete, false),
    ];
    put(&index, vec![a]);
    let ids = |q: ConflictQuery| -> Vec<String> {
        index
            .conflicts(&q)
            .unwrap()
            .into_iter()
            .map(|c| c.id)
            .collect()
    };
    assert_eq!(
        ids(ConflictQuery::default()),
        ["cf-0000000000a1", "cf-0000000000b1", "cf-0000000000b3"]
    );
    assert_eq!(
        ids(ConflictQuery {
            include_resolved: true,
            ticket: Some(tid("mt-mmmm")),
            ..ConflictQuery::default()
        }),
        ["cf-0000000000b1", "cf-0000000000b2", "cf-0000000000b3"]
    );
    assert_eq!(
        ids(ConflictQuery {
            kinds: Some(BTreeSet::from([ConflictKind::Claim])),
            ..ConflictQuery::default()
        }),
        ["cf-0000000000b1"]
    );

    let q = change(
        "rep1",
        hlc(1, 0),
        &[],
        vec![ask("Ship it?", None), ask("Rename?", None)],
    );
    let mut project = mini_project_fold(&[q]);
    let first = project.asks.keys().next().unwrap().clone();
    project.asks.get_mut(&first).unwrap().answer = Some(matyan_core::state::Answer {
        op: op_id(9, 0),
        hlc: hlc(2, 0),
        actor: "laptop/alice".into(),
        text: "yes".into(),
    });
    index.put_project(&project).unwrap();

    let inbox = index.inbox().unwrap();
    assert_eq!(inbox.asks.len(), 1);
    assert_eq!(inbox.asks[0].question, "Rename?");
    let conflict_ids: Vec<&str> = inbox.conflicts.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(
        conflict_ids,
        ["cf-0000000000a1", "cf-0000000000b3"],
        "claim conflicts excluded"
    );
    assert_eq!(ids_list(&inbox.review), ["mt-jjjj"]);
}

fn ids_list(list: &[TicketSummary]) -> Vec<&str> {
    ids(list)
}

#[test]
fn notes_status_counts_and_summaries() {
    let (_dir, index) = board();
    let mut a = ticket("mt-mmmm", "Notes", "todo", 2, 50);
    for (i, kind) in ["comment", "handoff", "comment"].iter().enumerate() {
        a.notes.push(Note {
            id: op_id(1, i as u32).to_string(),
            hlc: hlc(60 + i as u64, 0),
            actor: if i == 1 { "laptop/agent#1" } else { "desk/bob" }.into(),
            kind: kind.to_string(),
            body: format!("note {i}"),
        });
    }
    put(&index, vec![a]);
    let bodies = |q: NoteQuery| -> Vec<String> {
        index
            .notes(&q)
            .unwrap()
            .into_iter()
            .map(|n| n.note.body)
            .collect()
    };
    assert_eq!(bodies(NoteQuery::default()), ["note 2", "note 1", "note 0"]);
    assert_eq!(
        bodies(NoteQuery {
            kind: Some("handoff".into()),
            ..NoteQuery::default()
        }),
        ["note 1"]
    );
    assert_eq!(
        bodies(NoteQuery {
            actor: Some("desk/bob".into()),
            limit: Some(1),
            ..NoteQuery::default()
        }),
        ["note 2"]
    );
    assert!(
        bodies(NoteQuery {
            ticket: Some(tid("mt-aaaa")),
            ..NoteQuery::default()
        })
        .is_empty()
    );

    let counts: Vec<(Option<String>, Category, u64)> = index
        .status_counts()
        .unwrap()
        .into_iter()
        .map(|c| (c.status, c.category, c.count))
        .collect();
    assert_eq!(
        counts,
        vec![
            (Some("done".into()), Category::Done, 1),
            (Some("in_progress".into()), Category::Active, 1),
            (Some("review".into()), Category::Review, 1),
            (Some("todo".into()), Category::Todo, 6),
        ]
    );
    assert_eq!(
        ids(&index.tickets_in_statuses(["review", "done"]).unwrap()),
        ["mt-dddd", "mt-jjjj"]
    );

    let wanted = [
        tid("mt-kkkk"),
        tid("mt-zzzz"),
        tid("mt-ffff"),
        tid("mt-aaaa"),
    ];
    let sums = index.summaries(&wanted).unwrap();
    assert_eq!(
        ids(&sums),
        ["mt-kkkk", "mt-ffff", "mt-aaaa"],
        "input order, unknown left out"
    );
    assert!(!sums[0].exists);
    assert!(sums[1].deleted);
    // The compact JSON leaves out empty and absent values.
    let json = serde_json::to_value(&sums[0]).unwrap();
    assert!(json.get("labels").is_none() && json.get("claim").is_none());
    assert!(json.get("type").is_none());
    assert_eq!(json["exists"], json!(false));
}
