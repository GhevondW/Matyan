//! Many agents on one machine (T-0051, D3): 8 MCP server sessions, each with its own engine on
//! its own thread (its own lock descriptors and index connection, as separate processes have),
//! claim the same ticket at the same moment. Exactly one wins; the others are told who holds it;
//! the ticket has one holder and no lost claims.

mod common;

use std::sync::{Arc, Barrier};

use common::client::Client;
use common::project::Project;
use matyan_engine::ActorEnv;
use serde_json::json;

const AGENTS: usize = 8;

#[test]
fn eight_sessions_claim_one_ticket_and_exactly_one_wins() {
    let p = Arc::new(Project::dir_mode());
    let mut human = p.human();
    let t = human
        .create(&matyan_engine::CreateRequest {
            title: "Contended work".into(),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;

    let barrier = Arc::new(Barrier::new(AGENTS));
    let threads: Vec<_> = (0..AGENTS)
        .map(|i| {
            let p = Arc::clone(&p);
            let barrier = Arc::clone(&barrier);
            let t = t.clone();
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                rt.block_on(async move {
                    let env = ActorEnv {
                        session: Some(format!("s{i}")),
                        ..ActorEnv::default()
                    };
                    let mut c = Client::start(p.backend(env), Default::default());
                    c.initialize("claude-code").await;
                    // Open the project before the race, so the claims start together.
                    c.call("next", json!({})).await;
                    barrier.wait();
                    let r = c.call("claim", json!({"id": t})).await;
                    c.close().await.unwrap();
                    (format!("laptop/claude-code#s{i}"), r)
                })
            })
        })
        .collect();
    let results: Vec<(String, (String, bool))> =
        threads.into_iter().map(|h| h.join().unwrap()).collect();

    let winners: Vec<&(String, (String, bool))> =
        results.iter().filter(|(_, (_, err))| !err).collect();
    assert_eq!(winners.len(), 1, "{results:#?}");
    let (winner, (text, _)) = winners[0];
    assert_eq!(
        text,
        &format!("claimed {t} (status todo->in_progress, lease 30m)")
    );
    let session = winner.split('#').nth(1).unwrap();
    for (actor, (text, err)) in &results {
        if actor == winner {
            continue;
        }
        assert!(err);
        // The others are other sessions of the same agent: E_CLAIMED names the holder and the
        // lease left, and the hint says how to take it over if that session has ended.
        assert!(
            text.starts_with(&format!("error E_CLAIMED: {t} is held by ")),
            "{actor}: {text}"
        );
        assert!(text.contains(session), "{actor}: {text}");
        assert!(
            text.contains("(lease 30m left)") || text.contains("(lease 29m left)"),
            "{text}"
        );
        assert!(text.contains("\nhint: "), "{text}");
    }

    // One holder, nothing lost.
    let state = human.ticket_state(&t).unwrap();
    assert_eq!(state.claim.as_ref().unwrap().holder, *winner);
    assert!(state.lost_claims.is_empty(), "{:?}", state.lost_claims);
}

#[test]
fn eight_sessions_create_tickets_at_once_and_nothing_is_lost() {
    let p = Arc::new(Project::dir_mode());
    let barrier = Arc::new(Barrier::new(AGENTS));
    let threads: Vec<_> = (0..AGENTS)
        .map(|i| {
            let p = Arc::clone(&p);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                rt.block_on(async move {
                    let mut c = Client::start(
                        p.backend(ActorEnv {
                            session: Some(format!("w{i}")),
                            ..ActorEnv::default()
                        }),
                        Default::default(),
                    );
                    c.initialize("claude-code").await;
                    c.call("next", json!({})).await;
                    barrier.wait();
                    for n in 0..5 {
                        let (text, err) = c
                            .call("create", json!({"title": format!("agent {i} ticket {n}")}))
                            .await;
                        assert!(!err, "{text}");
                    }
                    c.close().await.unwrap();
                })
            })
        })
        .collect();
    for h in threads {
        h.join().unwrap();
    }
    let mut human = p.human();
    let all = human
        .list(&matyan_engine::ListFilter {
            limit: Some(1000),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(all.total, AGENTS * 5);
}
