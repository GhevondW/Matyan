//! Folded state: round trips, stale marks, refold, conflicts' `seq`, categories and rebuild.

mod common;

use std::collections::BTreeSet;

use common::*;
use matyan_core::state::{Candidate, Description, LostClaim};
use matyan_core::{Ask, ConflictKind, Note, ProjectState, TicketState};
use matyan_index::{Category, ClaimFilter, ConflictQuery, IndexError, LeaseRule, ListQuery};
use serde_json::{Value, json};

fn rich_state() -> TicketState {
    let mut s = ticket("mt-aaaa", "Fold engine", "in_progress", 1, 10);
    s = with_field(s, "assignee", json!("alice"));
    s = with_field(s, "type", json!("task"));
    s = with_field(s, "estimate", json!({"h": 3, "parts": [1, 2]}));
    s = with_set(s, "labels", &["core", "m1"]);
    s = with_set(s, "deps", &["mt-bbbb"]);
    s = with_set(s, "links", &["discovered_from:mt-cccc"]);
    s = with_set(s, "components", &["fold"]);
    s.description = Description {
        text: "Line one\nline two\n".into(),
        head: Some(fake_change_id(6)),
    };
    s.notes = vec![
        Note {
            id: op_id(7, 0).to_string(),
            hlc: hlc(11, 0),
            actor: "laptop/claude-code#s42".into(),
            kind: "handoff".into(),
            body: "Stopped at the merge3 port.".into(),
        },
        Note {
            id: format!("rev:{}", fake_change_id(8)),
            hlc: hlc(12, 0),
            actor: "desk/bob".into(),
            kind: "revision".into(),
            body: "Old text".into(),
        },
    ];
    s = with_claim(s, "laptop/claude-code#s42", T0 + 1_800_000);
    s.lost_claims = vec![LostClaim {
        op: op_id(9, 1),
        actor: "desk/agent#x".into(),
    }];
    let mut field_conflict = conflict("cf-000000000001", "mt-aaaa", ConflictKind::Field, false);
    // A candidate that set the field to null must come back as Some(null), not None.
    field_conflict.candidates[1] = Candidate {
        value: Some(Value::Null),
        ..field_conflict.candidates[1].clone()
    };
    s.conflicts = vec![
        field_conflict,
        conflict("cf-000000000002", "mt-aaaa", ConflictKind::Desc, true),
    ];
    s
}

#[test]
fn a_ticket_state_round_trips() {
    let (_dir, index) = open_temp();
    let s = rich_state();
    let put = index.put_ticket(&s).unwrap();
    assert!(put.changed);
    assert_eq!(
        put.new_conflicts,
        vec!["cf-000000000001", "cf-000000000002"]
    );
    assert_eq!(index.get_ticket(&s.id).unwrap().unwrap(), s);
    assert_eq!(index.get_ticket(&tid("mt-zzzz")).unwrap(), None);
    assert_eq!(index.ticket_ids().unwrap(), vec![s.id.clone()]);

    let sum = index.summary(&s.id).unwrap().unwrap();
    assert_eq!(sum.title, "Fold engine");
    assert_eq!(sum.status.as_deref(), Some("in_progress"));
    assert_eq!(sum.category, Category::Active);
    assert_eq!(sum.priority, 1);
    assert_eq!(sum.assignee.as_deref(), Some("alice"));
    assert_eq!(sum.ticket_type.as_deref(), Some("task"));
    assert_eq!(sum.labels, vec!["core", "m1"]);
    assert_eq!(sum.deps, vec![tid("mt-bbbb")]);
    assert_eq!(sum.created, Some(hlc(10, 0)));
    assert_eq!(sum.updated, Some(hlc(10, 0)));
    assert_eq!(sum.open_conflicts, 1);
    let claim = sum.claim.unwrap();
    assert_eq!(claim.holder, "laptop/claude-code#s42");
    assert_eq!(claim.expires_ms, T0 + 1_800_000);
    assert_eq!(
        claim.local_expires_ms, None,
        "its claiming change is not stored"
    );

    // Every stored conflict comes back the same through the conflict queries too.
    let all = index
        .conflicts(&ConflictQuery {
            include_resolved: true,
            ..ConflictQuery::default()
        })
        .unwrap();
    assert_eq!(all, s.conflicts);
    assert_eq!(
        index.conflict("cf-000000000001").unwrap().unwrap(),
        s.conflicts[0]
    );
    assert_eq!(index.conflict("cf-ffffffffffff").unwrap(), None);
}

#[test]
fn put_ticket_reports_changes_and_conflicts_keep_their_first_seq() {
    let (_dir, index) = open_temp();
    let mut s = ticket("mt-aaaa", "A", "todo", 2, 1);
    s.conflicts = vec![conflict(
        "cf-00000000000a",
        "mt-aaaa",
        ConflictKind::Field,
        false,
    )];
    let first = index.put_ticket(&s).unwrap();
    assert_eq!(first.new_conflicts, vec!["cf-00000000000a"]);
    let seq1 = index.version().unwrap().seq;
    assert_eq!(index.summary(&s.id).unwrap().unwrap().seq, seq1);

    // Same state: nothing written, seq unchanged.
    let same = index.put_ticket(&s).unwrap();
    assert!(!same.changed);
    assert_eq!(index.version().unwrap().seq, seq1);

    // Resolve the first conflict, add a second.
    s.conflicts[0].resolved_by = Some(op_id(5, 0));
    s.conflicts.push(conflict(
        "cf-00000000000b",
        "mt-aaaa",
        ConflictKind::Delete,
        false,
    ));
    let second = index.put_ticket(&s).unwrap();
    assert!(second.changed);
    assert_eq!(second.new_conflicts, vec!["cf-00000000000b"]);
    assert_eq!(second.resolved_conflicts, vec!["cf-00000000000a"]);
    let seq2 = index.version().unwrap().seq;
    assert!(seq2 > seq1);

    let new: Vec<String> = index
        .conflicts(&ConflictQuery {
            include_resolved: true,
            since_seq: Some(seq1),
            ..ConflictQuery::default()
        })
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(
        new,
        vec!["cf-00000000000b"],
        "the first conflict keeps its first seq"
    );
    assert_eq!(
        index.tickets_changed_since(seq1).unwrap(),
        vec![s.id.clone()]
    );
    assert!(index.tickets_changed_since(seq2).unwrap().is_empty());
}

#[test]
fn the_project_state_round_trips() {
    let (_dir, index) = open_temp();
    assert_eq!(index.get_project().unwrap(), ProjectState::default());
    let changes = vec![
        change("rep1", hlc(1, 0), &[], vec![config("lease_s", json!(600))]),
        change(
            "rep1",
            hlc(2, 0),
            &[],
            vec![
                ask("Ship it?", Some("mt-aaaa")),
                ask("Rename?", None),
                config("context", json!("Be terse.")),
            ],
        ),
    ];
    let mut project = mini_project_fold(&changes);
    // Answer the first ask by hand.
    let first: Ask = project.asks.values().next().unwrap().clone();
    project.asks.get_mut(&first.id).unwrap().answer = Some(matyan_core::state::Answer {
        op: op_id(0, 0),
        hlc: hlc(3, 0),
        actor: "laptop/alice".into(),
        text: "yes".into(),
    });
    assert!(index.put_project(&project).unwrap());
    assert_eq!(index.get_project().unwrap(), project);
    assert!(!index.put_project(&project).unwrap(), "unchanged");
    let open = index.asks(true).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].question, "Rename?");
    assert_eq!(index.asks(false).unwrap().len(), 2);
}

#[test]
fn categories_follow_the_statuses_setting() {
    let (_dir, index) = open_temp();
    index
        .put_ticket(&ticket("mt-aaaa", "A", "shipped", 2, 1))
        .unwrap();
    index
        .put_ticket(&ticket("mt-bbbb", "B", "done", 2, 2))
        .unwrap();
    let cat = |id: &str| index.summary(&tid(id)).unwrap().unwrap().category;
    assert_eq!(cat("mt-aaaa"), Category::Todo, "unknown status");
    assert_eq!(cat("mt-bbbb"), Category::Done);

    let changes = vec![change(
        "rep1",
        hlc(1, 0),
        &[],
        vec![config(
            "statuses",
            json!([
                {"name": "open", "category": "todo"},
                {"name": "shipped", "category": "done"}
            ]),
        )],
    )];
    index.put_project(&mini_project_fold(&changes)).unwrap();
    assert_eq!(cat("mt-aaaa"), Category::Done);
    assert_eq!(cat("mt-bbbb"), Category::Todo, "no longer listed");
    assert_eq!(
        index.status_categories().unwrap().category(Some("shipped")),
        Category::Done
    );
    // New puts use the setting too.
    index
        .put_ticket(&ticket("mt-cccc", "C", "shipped", 2, 3))
        .unwrap();
    assert_eq!(cat("mt-cccc"), Category::Done);
}

#[test]
fn ingest_and_refold_folds_touched_tickets_in_one_go() {
    let (_dir, index) = open_temp();
    let c1 = change(
        "rep1",
        hlc(1_000, 0),
        &[],
        vec![
            create("mt-aaaa"),
            set("mt-aaaa", "title", json!("Claim me")),
            set("mt-aaaa", "status", json!("todo")),
        ],
    );
    let c2 = change_by(
        actor("desk", "bob"),
        "rep2",
        hlc(2_000, 0),
        &[("rep1", hlc(1_000, 0))],
        vec![
            claim("mt-aaaa", 600),
            create("mt-bbbb"),
            config("lease_s", json!(900)),
        ],
    );
    let now = T0 + 5_000; // ingested 3 s after the claim's HLC
    let refresh = index
        .ingest_and_refold(
            &items(&[c1.clone(), c2.clone()]),
            now,
            mini_fold,
            mini_project_fold,
        )
        .unwrap();
    assert_eq!(refresh.ingested.inserted.len(), 2);
    assert_eq!(
        refresh.refolded.tickets,
        vec![tid("mt-aaaa"), tid("mt-bbbb")]
    );
    assert_eq!(refresh.refolded.changed.len(), 2);
    assert!(refresh.refolded.project && refresh.refolded.project_changed);
    assert!(index.stale().unwrap().is_empty());

    let a = index.get_ticket(&tid("mt-aaaa")).unwrap().unwrap();
    assert_eq!(a, mini_fold(&tid("mt-aaaa"), &[c1, c2.clone()]));
    let sum = index.summary(&tid("mt-aaaa")).unwrap().unwrap();
    let claim = sum.claim.clone().unwrap();
    assert_eq!(claim.holder, "desk/bob");
    assert_eq!(claim.expires_ms, T0 + 2_000 + 600_000);
    assert_eq!(claim.local_expires_ms, Some(now + 600_000));
    assert_eq!(
        claim.until_ms(LeaseRule::LocalBounded),
        T0 + 2_000 + 600_000
    );
    assert_eq!(sum.updated, Some(hlc(2_000, 0)));
    assert_eq!(
        index.get_project().unwrap().config("lease_s"),
        Some(&json!(900))
    );

    // `updated_by` is the actor of the last change that touched the ticket.
    let by: String = rusqlite::Connection::open(index.path().unwrap())
        .unwrap()
        .query_row(
            "SELECT updated_by FROM tickets WHERE id = 'mt-aaaa'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(by, "desk/bob");

    // Re-ingesting the same change refolds nothing.
    let again = index
        .ingest_and_refold(&items(&[c2]), now, mini_fold, mini_project_fold)
        .unwrap();
    assert!(again.ingested.is_empty());
    assert!(again.refolded.tickets.is_empty() && !again.refolded.project);
}

#[test]
fn a_far_future_claim_is_bounded_by_the_local_clock() {
    let (_dir, index) = open_temp();
    // A claim stamped 10 days ahead, stored now.
    let future = hlc(10 * 86_400_000, 0);
    let c = change(
        "rep1",
        future,
        &[],
        vec![create("mt-aaaa"), claim("mt-aaaa", 3600)],
    );
    index
        .ingest_and_refold(&items(&[c]), T0, mini_fold, mini_project_fold)
        .unwrap();
    let in_two_hours = T0 + 2 * 3_600_000;
    let claim = index
        .summary(&tid("mt-aaaa"))
        .unwrap()
        .unwrap()
        .claim
        .unwrap();
    assert!(claim.is_active(in_two_hours, LeaseRule::Hlc));
    assert!(!claim.is_active(in_two_hours, LeaseRule::LocalBounded));
    let claimed = |rule| {
        index
            .list(&ListQuery {
                claim: ClaimFilter::Claimed,
                now_ms: in_two_hours,
                lease_rule: rule,
                ..ListQuery::default()
            })
            .unwrap()
            .len()
    };
    assert_eq!(claimed(LeaseRule::Hlc), 1);
    assert_eq!(claimed(LeaseRule::LocalBounded), 0);
}

#[test]
fn stale_marks_last_until_the_ticket_is_put() {
    let (_dir, index) = open_temp();
    let c = change(
        "rep1",
        hlc(1, 0),
        &[],
        vec![create("mt-aaaa"), create("mt-bbbb"), config("x", json!(1))],
    );
    index.ingest(&items(&[c]), 1).unwrap();
    let stale = index.stale().unwrap();
    assert_eq!(
        stale.tickets,
        BTreeSet::from([tid("mt-aaaa"), tid("mt-bbbb")])
    );
    assert!(stale.project);

    index
        .put_ticket(&mini_fold(
            &tid("mt-aaaa"),
            &index.changes_for_ticket(&tid("mt-aaaa")).unwrap(),
        ))
        .unwrap();
    assert_eq!(
        index.stale().unwrap().tickets,
        BTreeSet::from([tid("mt-bbbb")])
    );

    let refolded = index.refold_stale(mini_fold, mini_project_fold).unwrap();
    assert_eq!(refolded.tickets, vec![tid("mt-bbbb")]);
    assert!(refolded.project);
    assert!(index.stale().unwrap().is_empty());

    index.mark_all_stale().unwrap();
    let all = index.stale().unwrap();
    assert_eq!(all.tickets.len(), 2);
    assert!(all.project);
    let refolded = index.refold_stale(mini_fold, mini_project_fold).unwrap();
    assert!(refolded.changed.is_empty(), "same changes, same states");
    assert!(!refolded.project_changed);
}

#[test]
fn a_fold_that_returns_another_ticket_is_an_error_and_rolls_back() {
    let (_dir, index) = open_temp();
    index
        .ingest(
            &items(&[change("rep1", hlc(1, 0), &[], vec![create("mt-aaaa")])]),
            1,
        )
        .unwrap();
    let err = index
        .refold_stale(|_, _| TicketState::new(tid("mt-zzzz")), mini_project_fold)
        .unwrap_err();
    assert!(matches!(err, IndexError::BadData(_)), "{err}");
    assert_eq!(
        index.stale().unwrap().tickets,
        BTreeSet::from([tid("mt-aaaa")])
    );
    assert!(index.ticket_ids().unwrap().is_empty());
}

#[test]
fn rebuild_replaces_everything_and_keeps_ingest_times_binding_and_seq() {
    let (_dir, index) = open_temp();
    index
        .bind("matyan", "branch:/repo/.git#matyan-data")
        .unwrap();
    let old = change("rep1", hlc(1, 0), &[], vec![create("mt-aaaa")]);
    let stray = change("rep1", hlc(2, 0), &[], vec![create("mt-zzzz")]);
    index
        .ingest_and_refold(
            &items(&[old.clone(), stray]),
            1_000,
            mini_fold,
            mini_project_fold,
        )
        .unwrap();
    let before = index.meta().unwrap();

    let new = change(
        "rep2",
        hlc(3, 0),
        &[],
        vec![create("mt-bbbb"), config("k", json!(1))],
    );
    let refresh = index
        .rebuild(
            &items(&[old.clone(), new.clone()]),
            5_000,
            mini_fold,
            mini_project_fold,
        )
        .unwrap();
    assert_eq!(
        refresh.ingested.inserted,
        vec![old.id.clone(), new.id.clone()]
    );
    assert_eq!(
        refresh.refolded.tickets,
        vec![tid("mt-aaaa"), tid("mt-bbbb")]
    );

    let after = index.meta().unwrap();
    assert_ne!(after.epoch, before.epoch);
    assert!(after.seq > before.seq);
    assert_eq!(after.project.as_deref(), Some("matyan"));
    assert_eq!(
        after.location.as_deref(),
        Some("branch:/repo/.git#matyan-data")
    );
    assert_eq!(index.ingested_ms(&old.id).unwrap(), Some(1_000));
    assert_eq!(index.ingested_ms(&new.id).unwrap(), Some(5_000));
    assert_eq!(
        index.ticket_ids().unwrap(),
        vec![tid("mt-aaaa"), tid("mt-bbbb")]
    );
    assert_eq!(index.get_project().unwrap().config("k"), Some(&json!(1)));
    assert!(index.stale().unwrap().is_empty());
}
