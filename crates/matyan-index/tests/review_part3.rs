//! Regression tests from the part 3 review (index): ready-work order and dependencies, the
//! inbox, categories and `default_status`, recategorized rows' `seq`, and rebuilds racing a
//! newer Matyan.

mod common;

use common::*;
use matyan_core::{ConflictKind, TicketState};
use matyan_index::{
    Category, ConflictQuery, INDEX_FILE_NAME, Index, IndexError, ReadyQuery, TicketSummary,
};
use rusqlite::Connection;
use serde_json::json;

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
            Ok::<_, IndexError>(())
        })
        .unwrap();
}

fn ready(index: &Index) -> Vec<TicketSummary> {
    index
        .ready(&ReadyQuery {
            now_ms: NOW,
            ..ReadyQuery::default()
        })
        .unwrap()
}

/// A ticket whose first `create` is op `index` of change `change`, from `replica`.
fn created_by(mut s: TicketState, replica: &str, change: u8, index: u32) -> TicketState {
    s.created.as_mut().unwrap().op = op_id(change, index);
    s.created_replica = Some(rid(replica));
    s
}

#[test]
fn ready_work_is_in_the_order_of_next() {
    let (_dir, index) = open_temp();
    // Same change, same HLC: array order (ops 2, 9, 10), not ID order and not "10" < "9".
    let first = created_by(ticket("mt-zzzz", "First", "todo", 1, 1), "rep1", 1, 2);
    let second = created_by(ticket("mt-yyyy", "Second", "todo", 1, 1), "rep1", 1, 9);
    let third = created_by(ticket("mt-xxxx", "Third", "todo", 1, 1), "rep1", 1, 10);
    // No priority: after priority 4, not with the 2s (format.md 8.9).
    let mut unset = created_by(ticket("mt-aaaa", "No priority", "todo", 2, 0), "rep1", 1, 0);
    unset.fields.remove("priority");
    let low = created_by(ticket("mt-bbbb", "Low", "todo", 4, 5), "rep1", 1, 0);
    put(&index, vec![first, second, third, unset, low]);
    assert_eq!(
        ids(&ready(&index)),
        ["mt-zzzz", "mt-yyyy", "mt-xxxx", "mt-bbbb", "mt-aaaa"]
    );
    // The summary still reports 2 for "never set".
    let summary = index.summary(&tid("mt-aaaa")).unwrap().unwrap();
    assert_eq!(summary.priority, 2);
}

#[test]
fn ready_work_with_one_hlc_orders_by_replica_before_change() {
    let (_dir, index) = open_temp();
    // Same HLC and priority; replica `aaaa` sorts first although its change ID is greater.
    let a = created_by(ticket("mt-zzzz", "A", "todo", 1, 1), "aaaa", 9, 0);
    let b = created_by(ticket("mt-yyyy", "B", "todo", 1, 1), "bbbb", 1, 0);
    put(&index, vec![b, a]);
    assert_eq!(ids(&ready(&index)), ["mt-zzzz", "mt-yyyy"]);
}

#[test]
fn a_dependency_on_an_uncreated_ticket_blocks_ready_work() {
    let (_dir, index) = open_temp();
    // mt-gggg has ops (status done) but no `create`: it does not exist (format.md 8.9).
    let ghost = with_field(TicketState::new(tid("mt-gggg")), "status", json!("done"));
    let waits = with_set(
        ticket("mt-cccc", "Waits", "todo", 0, 6),
        "deps",
        &["mt-gggg"],
    );
    let done = ticket("mt-dddd", "Done", "done", 0, 1);
    let ok = with_set(ticket("mt-eeee", "Ok", "todo", 0, 7), "deps", &["mt-dddd"]);
    put(&index, vec![ghost, waits, done, ok]);
    assert_eq!(ids(&ready(&index)), ["mt-eeee"]);
}

#[test]
fn the_inbox_leaves_out_conflicts_of_uncreated_tickets() {
    let (_dir, index) = open_temp();
    let mut real = ticket("mt-aaaa", "Real", "todo", 2, 1);
    real.conflicts = vec![conflict(
        "cf-0000000000a1",
        "mt-aaaa",
        ConflictKind::Field,
        false,
    )];
    let mut ghost = TicketState::new(tid("mt-nnnn"));
    ghost.conflicts = vec![conflict(
        "cf-0000000000c1",
        "mt-nnnn",
        ConflictKind::Field,
        false,
    )];
    put(&index, vec![real, ghost]);
    // `conflicts` lists every stored conflict; the inbox only those of existing tickets.
    let all: Vec<String> = index
        .conflicts(&ConflictQuery::default())
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(all, ["cf-0000000000a1", "cf-0000000000c1"]);
    let inbox: Vec<String> = index
        .inbox()
        .unwrap()
        .conflicts
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(inbox, ["cf-0000000000a1"]);
}

#[test]
fn recategorized_rows_get_the_transactions_seq() {
    let (_dir, index) = open_temp();
    put(
        &index,
        vec![
            ticket("mt-aaaa", "A", "shipped", 2, 1),
            ticket("mt-bbbb", "B", "todo", 2, 2),
        ],
    );
    let cat = |id: &str| index.summary(&tid(id)).unwrap().unwrap().category;
    assert_eq!(cat("mt-aaaa"), Category::Todo, "unknown status");
    let before = index.version().unwrap().seq;
    let changes = vec![change(
        "rep1",
        hlc(1, 0),
        &[],
        vec![config(
            "statuses",
            json!([{"name": "shipped", "category": "done"}]),
        )],
    )];
    index.put_project(&mini_project_fold(&changes)).unwrap();
    assert_eq!(cat("mt-aaaa"), Category::Done);
    assert_eq!(cat("mt-bbbb"), Category::Todo, "`todo` is no longer listed");
    let after = index.version().unwrap().seq;
    assert!(after > before);
    // Only mt-aaaa's category changed: mt-bbbb was `todo` and still is.
    assert_eq!(
        index.tickets_changed_since(before).unwrap(),
        [tid("mt-aaaa")]
    );
    assert_eq!(index.summary(&tid("mt-aaaa")).unwrap().unwrap().seq, after);
}

#[test]
fn a_ticket_without_status_follows_default_status() {
    let (_dir, index) = open_temp();
    let mut no_status = ticket("mt-aaaa", "A", "todo", 2, 1);
    no_status.fields.remove("status");
    index.put_ticket(&no_status).unwrap();
    let cat = |id: &str| index.summary(&tid(id)).unwrap().unwrap().category;
    assert_eq!(cat("mt-aaaa"), Category::Todo);

    // `default_status` names a status in category `active`.
    let changes = vec![change(
        "rep1",
        hlc(1, 0),
        &[],
        vec![config("default_status", json!("in_progress"))],
    )];
    index.put_project(&mini_project_fold(&changes)).unwrap();
    assert_eq!(cat("mt-aaaa"), Category::Active, "recategorized");
    assert_eq!(
        index.status_categories().unwrap().category(None),
        Category::Active
    );
    assert!(
        ready(&index).is_empty(),
        "an active ticket is not ready work"
    );
    let mut later = ticket("mt-bbbb", "B", "todo", 2, 2);
    later.fields.remove("status");
    index.put_ticket(&later).unwrap();
    assert_eq!(cat("mt-bbbb"), Category::Active, "new puts use it too");
}

#[test]
fn an_empty_statuses_list_makes_every_status_todo() {
    let (_dir, index) = open_temp();
    index
        .put_ticket(&ticket("mt-aaaa", "A", "done", 2, 1))
        .unwrap();
    let changes = vec![change(
        "rep1",
        hlc(1, 0),
        &[],
        vec![config("statuses", json!([]))],
    )];
    index.put_project(&mini_project_fold(&changes)).unwrap();
    // As in core's settings: the list is used as given, and an unlisted status is `todo`.
    assert_eq!(
        index.summary(&tid("mt-aaaa")).unwrap().unwrap().category,
        Category::Todo
    );
}

#[test]
fn rebuild_and_reset_refuse_an_index_a_newer_matyan_built_since_open() {
    // This process opened a current index; then a newer Matyan rebuilt the file (fold 2)
    // while this one waited for the write lock.
    let (dir, index) = open_temp();
    let path = dir.path().join(INDEX_FILE_NAME);
    Connection::open(&path)
        .unwrap()
        .execute("UPDATE meta SET value = '2' WHERE key = 'fold_version'", [])
        .unwrap();
    let fold_version = || -> String {
        Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT value FROM meta WHERE key = 'fold_version'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    let c = change("rep1", hlc(1, 0), &[], vec![create("mt-aaaa")]);
    let err = index
        .rebuild(&items(&[c]), T0, mini_fold, mini_project_fold)
        .unwrap_err();
    assert!(
        matches!(err, IndexError::NewerIndex { found_fold: 2, .. }),
        "{err}"
    );
    assert_eq!(fold_version(), "2", "the newer index is left alone");
    let err = index.reset().unwrap_err();
    assert!(matches!(err, IndexError::NewerIndex { .. }), "{err}");
    assert_eq!(fold_version(), "2");
}
