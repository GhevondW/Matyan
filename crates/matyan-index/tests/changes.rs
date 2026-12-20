//! Ingest, total order, replicas, `seen` vectors and file bookkeeping.

mod common;

use std::collections::{BTreeMap, BTreeSet, HashSet};

use common::*;
use matyan_core::validate::{decode_change_file, encode_valid};
use matyan_core::{ChangeRecord, Hlc, ReplicaId};
use matyan_index::{DirEntry, IndexError, IngestItem, Rejected};
use serde_json::json;

fn ids(records: &[ChangeRecord]) -> Vec<String> {
    records.iter().map(|r| r.id.to_string()).collect()
}

#[test]
fn ingest_stores_changes_and_reports_what_they_touch() {
    let (_dir, index) = open_temp();
    let a = change(
        "rep1",
        hlc(1, 0),
        &[],
        vec![create("mt-aaaa"), set("mt-aaaa", "title", json!("A"))],
    );
    let b = change(
        "rep2",
        hlc(2, 0),
        &[],
        vec![create("mt-bbbb"), config("lease_s", json!(600))],
    );
    let q = change(
        "rep2",
        hlc(3, 0),
        &[],
        vec![ask("Ship it?", Some("mt-aaaa"))],
    );
    let out = index
        .ingest(&items(&[a.clone(), b.clone(), q.clone()]), 42)
        .unwrap();

    assert_eq!(out.inserted, vec![a.id.clone(), b.id.clone(), q.id.clone()]);
    assert_eq!(out.skipped, 0);
    assert_eq!(
        out.tickets,
        BTreeSet::from([tid("mt-aaaa"), tid("mt-bbbb")])
    );
    assert!(out.project);
    assert_eq!(out.seq, Some(1));

    assert_eq!(index.change_count().unwrap(), 3);
    assert_eq!(
        index.known_change_ids().unwrap(),
        [a.id.clone(), b.id.clone(), q.id.clone()]
            .into_iter()
            .collect()
    );
    let (path, bytes, _) = encode_valid(&a.change).unwrap();
    assert!(index.known_paths().unwrap().contains(&path));
    assert!(index.contains_change(&a.id).unwrap());

    let file = index.change_file(&a.id).unwrap().unwrap();
    assert_eq!(file.path, path);
    assert_eq!(file.size, bytes.len() as u64);
    assert_eq!(file.hlc, hlc(1, 0));
    assert_eq!(file.replica, rid("rep1"));
    assert_eq!(file.actor_id, "rep1/agent");
    assert!(!file.committed);
    assert_eq!(file.ingested_ms, 42);
    assert_eq!(file.seq, 1);
    assert_eq!(index.ingested_ms(&a.id).unwrap(), Some(42));

    // The stored bytes are the exact file, and decode back to the same record.
    assert_eq!(index.change_bytes(&a.id).unwrap().unwrap(), bytes);
    assert_eq!(decode_change_file(&path, &bytes).unwrap(), a);
    assert_eq!(index.get_change(&a.id).unwrap().unwrap(), a);

    // An `ask` that names a ticket is a project op, not a ticket op.
    assert!(index.tickets_of_change(&q.id).unwrap().is_empty());
    assert_eq!(
        index.tickets_of_change(&b.id).unwrap(),
        BTreeSet::from([tid("mt-bbbb")])
    );
    assert_eq!(ids(&index.project_changes().unwrap()), ids(&[b, q]));
}

#[test]
fn ingesting_a_change_again_is_a_no_op() {
    let (_dir, index) = open_temp();
    let a = change("rep1", hlc(1, 0), &[], vec![create("mt-aaaa")]);
    let b = change("rep1", hlc(2, 0), &[], vec![create("mt-bbbb")]);
    let first = index.ingest(&items(std::slice::from_ref(&a)), 1).unwrap();
    assert_eq!(first.inserted.len(), 1);
    let seq = index.version().unwrap().seq;

    let again = index.ingest(&items(std::slice::from_ref(&a)), 99).unwrap();
    assert!(again.is_empty());
    assert_eq!(again.skipped, 1);
    assert!(again.tickets.is_empty());
    assert_eq!(again.seq, None);
    assert_eq!(
        index.version().unwrap().seq,
        seq,
        "a no-op ingest does not bump seq"
    );
    assert_eq!(
        index.ingested_ms(&a.id).unwrap(),
        Some(1),
        "first ingest time kept"
    );

    // Duplicates inside one batch.
    let batch = index.ingest(&items(&[b.clone(), a, b]), 2).unwrap();
    assert_eq!(batch.inserted.len(), 1);
    assert_eq!(batch.skipped, 2);
    assert_eq!(index.change_count().unwrap(), 2);
    assert_eq!(index.replicas().unwrap()[0].count, 2);
}

#[test]
fn changes_come_back_in_total_order_whatever_the_ingest_order() {
    let t = "mt-aaaa";
    // HLC ties broken by replica, then by change ID; counters compared as numbers (9 < 10).
    let mut records = vec![
        change("rep2", hlc(5, 10), &[], vec![set(t, "title", json!("w10"))]),
        change("rep2", hlc(5, 9), &[], vec![set(t, "title", json!("w9"))]),
        change("rep1", hlc(7, 0), &[], vec![set(t, "title", json!("r1"))]),
        change("rep3", hlc(7, 0), &[], vec![set(t, "title", json!("r3"))]),
        change("rep2", hlc(7, 0), &[], vec![set(t, "title", json!("r2"))]),
        change(
            "rep2",
            hlc(7, 0),
            &[],
            vec![set(t, "title", json!("r2 again"))],
        ),
        change("rep9", hlc(1, 0), &[], vec![create(t)]),
        change(
            "rep1",
            hlc(100, 0),
            &[],
            vec![config("x", json!(1)), create("mt-bbbb")],
        ),
        change("rep4", hlc(50, 0), &[], vec![config("y", json!(2))]),
    ];
    let mut expected = records.clone();
    expected.sort_by(|a, b| a.order_key().cmp(&b.order_key()));

    let (_dir, index) = open_temp();
    records.reverse();
    let (first, second) = records.split_at(4);
    index.ingest(&items(second), 1).unwrap();
    index.ingest(&items(first), 2).unwrap();

    let all = index.all_changes().unwrap();
    assert_eq!(ids(&all), ids(&expected));
    let for_ticket: Vec<_> = expected
        .iter()
        .filter(|r| r.change.ops.iter().any(|op| op.ticket() == Some(&tid(t))))
        .cloned()
        .collect();
    assert_eq!(index.changes_for_ticket(&tid(t)).unwrap(), for_ticket);
    let project: Vec<_> = expected
        .iter()
        .filter(|r| r.change.ops.iter().any(|op| op.ticket().is_none()))
        .cloned()
        .collect();
    assert_eq!(ids(&index.project_changes().unwrap()), ids(&project));
    assert_eq!(index.changes_for_ticket(&tid("mt-zzzz")).unwrap(), vec![]);

    let files: Vec<String> = index
        .change_files()
        .unwrap()
        .iter()
        .map(|f| f.id.to_string())
        .collect();
    assert_eq!(files, ids(&expected));
}

#[test]
fn max_hlc_and_replicas_track_the_greatest_hlc_not_the_last_ingested() {
    let (_dir, index) = open_temp();
    assert_eq!(index.max_hlc().unwrap(), None);
    index
        .ingest(
            &items(&[
                change("rep1", hlc(9, 4), &[], vec![create("mt-aaaa")]),
                change("rep1", hlc(9, 3), &[], vec![create("mt-bbbb")]),
                change("rep2", hlc(2, 0), &[], vec![create("mt-cccc")]),
                change("rep1", hlc(1, 0), &[], vec![create("mt-dddd")]),
            ]),
            1,
        )
        .unwrap();
    assert_eq!(index.max_hlc().unwrap(), Some(hlc(9, 4)));
    let replicas = index.replicas().unwrap();
    assert_eq!(replicas.len(), 2);
    assert_eq!(
        (
            replicas[0].replica.as_str(),
            replicas[0].max_hlc,
            replicas[0].count
        ),
        ("rep1", hlc(9, 4), 3)
    );
    assert_eq!(
        (
            replicas[1].replica.as_str(),
            replicas[1].max_hlc,
            replicas[1].count
        ),
        ("rep2", hlc(2, 0), 1)
    );
}

#[test]
fn seen_vector_follows_the_bounded_rule() {
    let (_dir, index) = open_temp();
    let own = rid("self");
    index
        .ingest(
            &items(&[
                // rep1 touched A early, then only C, later: its max is over all its changes.
                change("rep1", hlc(1, 0), &[], vec![create("mt-aaaa")]),
                change("rep1", hlc(50, 2), &[], vec![create("mt-cccc")]),
                // rep2 only touched B.
                change("rep2", hlc(60, 0), &[], vec![create("mt-bbbb")]),
                // rep3 touched A, and later wrote a project-only change.
                change(
                    "rep3",
                    hlc(5, 0),
                    &[],
                    vec![note("mt-aaaa", "comment", "hi")],
                ),
                change("rep3", hlc(70, 0), &[], vec![config("k", json!(true))]),
                // An `ask` that references A is not a ticket op on A.
                change("rep4", hlc(80, 0), &[], vec![ask("?", Some("mt-aaaa"))]),
                // Our own replica is never listed.
                change(
                    "self",
                    hlc(90, 0),
                    &[],
                    vec![note("mt-aaaa", "comment", "me")],
                ),
            ]),
            1,
        )
        .unwrap();

    let a = tid("mt-aaaa");
    let b = tid("mt-bbbb");
    assert_eq!(
        index.seen_vector([&a], &own).unwrap(),
        BTreeMap::from([(rid("rep1"), hlc(50, 2)), (rid("rep3"), hlc(70, 0))])
    );
    assert_eq!(
        index.seen_vector([&a, &b], &own).unwrap(),
        BTreeMap::from([
            (rid("rep1"), hlc(50, 2)),
            (rid("rep2"), hlc(60, 0)),
            (rid("rep3"), hlc(70, 0)),
        ])
    );
    assert_eq!(
        index.seen_vector([&b], &rid("rep2")).unwrap(),
        BTreeMap::new()
    );
    assert_eq!(
        index.seen_vector(std::iter::empty(), &own).unwrap(),
        BTreeMap::new()
    );
    assert_eq!(
        index.seen_vector([&tid("mt-zzzz")], &own).unwrap(),
        BTreeMap::new()
    );
    let all: Vec<ReplicaId> = index.seen_all(&own).unwrap().into_keys().collect();
    assert_eq!(
        all,
        vec![rid("rep1"), rid("rep2"), rid("rep3"), rid("rep4")]
    );
    // A `seen` vector built here passes validation (no own replica).
    let seen = index.seen_vector([&a], &own).unwrap();
    let next = Hlc::next(index.max_hlc().unwrap(), T0);
    let c = matyan_core::Change {
        v: 1,
        hlc: next,
        replica: own,
        actor: actor("self", "agent"),
        seen,
        ops: vec![note("mt-aaaa", "comment", "next")],
        extra: BTreeMap::new(),
    };
    assert!(encode_valid(&c).is_ok());
}

#[test]
fn a_record_whose_raw_json_does_not_match_its_id_is_refused_and_nothing_is_stored() {
    let (_dir, index) = open_temp();
    let good = change("rep1", hlc(1, 0), &[], vec![create("mt-aaaa")]);
    let mut bad = change("rep1", hlc(2, 0), &[], vec![create("mt-bbbb")]);
    bad.raw["actor"]["name"] = json!("someone-else");
    let err = index.ingest(&items(&[good, bad.clone()]), 1).unwrap_err();
    assert!(
        matches!(err, IndexError::RecordMismatch(ref id) if *id == bad.id),
        "{err}"
    );
    assert_eq!(index.change_count().unwrap(), 0, "the batch rolled back");
    assert_eq!(index.version().unwrap().seq, 0);
    assert!(index.stale().unwrap().is_empty());
}

#[test]
fn file_bookkeeping() {
    let (_dir, index) = open_temp();
    let a = change("rep1", hlc(1, 0), &[], vec![create("mt-aaaa")]);
    let b = change("rep1", hlc(2, 0), &[], vec![create("mt-bbbb")]);
    let c = change("rep1", hlc(3, 0), &[], vec![create("mt-cccc")]);
    index
        .ingest(
            &[
                IngestItem::new(a.clone()).with_mtime_ns(7),
                IngestItem::new(b.clone())
                    .with_path("proj/ops/x.json")
                    .with_committed(true),
                IngestItem::new(c.clone()),
            ],
            1,
        )
        .unwrap();
    assert_eq!(index.pending_count().unwrap(), 2);
    let pending: Vec<_> = index
        .pending_changes()
        .unwrap()
        .into_iter()
        .map(|f| f.id)
        .collect();
    assert_eq!(pending, vec![a.id.clone(), c.id.clone()]);
    assert_eq!(
        index.change_file(&b.id).unwrap().unwrap().path,
        "proj/ops/x.json"
    );
    assert_eq!(index.change_file(&a.id).unwrap().unwrap().mtime_ns, Some(7));

    assert_eq!(index.set_committed([&a.id], true).unwrap(), 1);
    assert_eq!(index.set_committed([&a.id], true).unwrap(), 0);
    let c_path = index.change_file(&c.id).unwrap().unwrap().path;
    assert_eq!(
        index.set_committed_paths([c_path.as_str()], true).unwrap(),
        1
    );
    assert_eq!(index.pending_count().unwrap(), 0);
    assert_eq!(
        index
            .set_committed_paths(vec![c_path.clone()], false)
            .unwrap(),
        1
    );
    assert_eq!(index.pending_count().unwrap(), 1);

    assert!(index.set_mtime_ns(&c_path, Some(99)).unwrap());
    assert!(!index.set_mtime_ns("ops/none.json", Some(1)).unwrap());
    assert_eq!(
        index.change_file(&c.id).unwrap().unwrap().mtime_ns,
        Some(99)
    );

    let d1 = DirEntry {
        path: "ops".into(),
        mtime_ns: 10,
        listed_at_ms: 100,
    };
    let d2 = DirEntry {
        path: "ops/2026-12".into(),
        mtime_ns: 20,
        listed_at_ms: 200,
    };
    index.put_dirs(&[d1.clone(), d2.clone()]).unwrap();
    let d2b = DirEntry {
        mtime_ns: 21,
        ..d2.clone()
    };
    index.put_dirs(std::slice::from_ref(&d2b)).unwrap();
    assert_eq!(index.dirs().unwrap(), vec![d1.clone(), d2b]);
    index.remove_dir("ops/2026-12").unwrap();
    assert_eq!(index.dirs().unwrap(), vec![d1]);

    let r = Rejected {
        path: "ops/2026-12/bad.json".into(),
        reason: "not_canonical".into(),
        checked_at_ms: 5,
    };
    index.replace_rejected(std::slice::from_ref(&r)).unwrap();
    assert_eq!(index.rejected().unwrap(), vec![r]);
    index.replace_rejected(&[]).unwrap();
    assert!(index.rejected().unwrap().is_empty());
}

#[test]
fn known_paths_in_returns_only_the_paths_under_the_given_directories() {
    let (_dir, index) = open_temp();
    let a = change("rep1", hlc(1, 0), &[], vec![create("mt-aaaa")]);
    let b = change("rep1", hlc(2, 0), &[], vec![create("mt-bbbb")]);
    let c = change("rep1", hlc(3, 0), &[], vec![create("mt-cccc")]);
    let d = change("rep1", hlc(4, 0), &[], vec![create("mt-dddd")]);
    let e = change("rep1", hlc(5, 0), &[], vec![create("mt-eeee")]);
    let paths = [
        "ops/2026-11/a.json",
        "ops/2026-12/b.json",
        "ops/2026-12/sub/c.json",
        // Shares the prefix `ops/2026-1` without being under `ops/2026-12/`.
        "ops/2026-120/d.json",
        "ops/2026-12.json",
    ];
    let records = [a, b, c, d, e];
    let items: Vec<IngestItem> = records
        .iter()
        .zip(paths)
        .map(|(r, p)| IngestItem::new(r.clone()).with_path(p))
        .collect();
    index.ingest(&items, 1).unwrap();

    let set = |ps: &[&str]| ps.iter().map(|p| p.to_string()).collect::<HashSet<_>>();
    assert_eq!(
        index.known_paths_in(["ops/2026-12"]).unwrap(),
        set(&["ops/2026-12/b.json", "ops/2026-12/sub/c.json"])
    );
    assert_eq!(
        index
            .known_paths_in(["ops/2026-11/", "ops/2026-12"])
            .unwrap(),
        set(&[
            "ops/2026-11/a.json",
            "ops/2026-12/b.json",
            "ops/2026-12/sub/c.json"
        ])
    );
    assert!(index.known_paths_in(["ops/2025-01"]).unwrap().is_empty());
    assert!(index.known_paths_in(Vec::<&str>::new()).unwrap().is_empty());
    // Every directory together gives what `known_paths` gives.
    assert_eq!(
        index
            .known_paths_in(["ops/2026-11", "ops/2026-12", "ops/2026-120"])
            .unwrap(),
        index
            .known_paths()
            .unwrap()
            .into_iter()
            .filter(|p| p != "ops/2026-12.json")
            .collect()
    );
}
