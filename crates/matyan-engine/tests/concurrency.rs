//! Many writers on one machine (D3: no daemon, one write lock): no lost writes, exactly one
//! claim wins, every change valid, and each engine sees the others' writes on its next call.

mod common;

use std::sync::{Arc, Barrier};

use common::Fixture;
use matyan_engine::*;

#[test]
fn writes_by_another_engine_appear_after_refresh() {
    let f = Fixture::dir_mode();
    let mut a = f.human();
    let mut b = f.agent("claude-code", "s1");
    assert_eq!(a.list(&ListFilter::default()).unwrap().total, 0);
    let id = b
        .create(&CreateRequest {
            title: "From b".into(),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    // The next call of `a` sees it.
    let l = a.list(&ListFilter::default()).unwrap();
    assert_eq!(l.total, 1);
    assert_eq!(l.tickets[0].id, id);
    let v1 = a.version().unwrap();
    b.comment(&id, "more", None).unwrap();
    a.refresh().unwrap();
    assert!(a.version().unwrap().seq > v1.seq);
    assert_eq!(a.ticket(&id).unwrap().notes.len(), 1);
}

#[test]
fn many_threads_create_and_claim() {
    let f = Arc::new(Fixture::dir_mode());
    let mut alice = f.human();
    let contested = alice
        .create(&CreateRequest {
            title: "Everyone wants this".into(),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    const THREADS: usize = 6;
    const EACH: usize = 8;
    let barrier = Arc::new(Barrier::new(THREADS));
    let handles: Vec<_> = (0..THREADS)
        .map(|i| {
            let f = f.clone();
            let barrier = barrier.clone();
            let contested = contested.clone();
            std::thread::spawn(move || {
                let mut e = f.agent("claude-code", &format!("t{i}"));
                barrier.wait();
                let mut created = Vec::new();
                for n in 0..EACH {
                    let r = e
                        .create(&CreateRequest {
                            title: format!("t{i} n{n}"),
                            ..Default::default()
                        })
                        .unwrap();
                    created.push(r.ticket.id);
                }
                let claim = e.claim(&ClaimRequest {
                    id: contested,
                    ..Default::default()
                });
                (created, claim.map(|c| c.claim).map_err(|e| e.code))
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let wins = results.iter().filter(|(_, c)| c.is_ok()).count();
    assert_eq!(wins, 1, "{results:?}");
    for (_, c) in &results {
        if let Err(code) = c {
            assert_eq!(*code, ErrorCode::Claimed);
        }
    }
    let mut all: Vec<String> = results.iter().flat_map(|(c, _)| c.clone()).collect();
    all.sort();
    all.dedup();
    assert_eq!(all.len(), THREADS * EACH, "IDs are unique");
    let l = alice.list(&ListFilter::default()).unwrap();
    assert_eq!(l.total, THREADS * EACH + 1, "no lost writes");
    // Every file on disk is valid, and every HLC is distinct.
    let scan = matyan_store::changes::validate_all(&f.data_dir()).unwrap();
    assert!(scan.invalid.is_empty());
    let mut hlcs: Vec<_> = scan.changes.iter().map(|c| c.record.change.hlc).collect();
    let n = hlcs.len();
    hlcs.sort();
    hlcs.dedup();
    assert_eq!(hlcs.len(), n);
    let t = alice.ticket(&contested).unwrap();
    assert!(t.ticket.claim.unwrap().active);
    assert!(
        t.conflicts.is_empty(),
        "one machine never conflicts with itself"
    );
}

#[test]
fn next_with_claim_never_gives_two_agents_one_ticket() {
    let f = Arc::new(Fixture::dir_mode());
    let mut alice = f.human();
    for i in 0..4 {
        alice
            .create(&CreateRequest {
                title: format!("Work {i}"),
                ..Default::default()
            })
            .unwrap();
    }
    const AGENTS: usize = 4;
    let barrier = Arc::new(Barrier::new(AGENTS));
    let handles: Vec<_> = (0..AGENTS)
        .map(|i| {
            let f = f.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let mut e = f.agent(&format!("agent{i}"), "s");
                barrier.wait();
                e.next_claim(&NextClaimRequest::default())
                    .unwrap()
                    .ticket
                    .map(|t| t.ticket.id)
            })
        })
        .collect();
    let mut got: Vec<String> = handles
        .into_iter()
        .map(|h| h.join().unwrap().expect("each gets one"))
        .collect();
    got.sort();
    got.dedup();
    assert_eq!(got.len(), AGENTS);
}
