//! Several machines (brief section 6): seeded random edits on three machines synced in random
//! orders converge to identical states; a double claim across machines ends with the earliest
//! claim holding and the loser told so; a dependency cycle made on two machines shows on both.

#[path = "common/machines.rs"]
mod machines;

use machines::{Machine, Rng, World, assert_converged};
use matyan_engine::*;

fn create(e: &mut Engine, title: &str) -> String {
    e.create(&CreateRequest {
        title: title.into(),
        ..Default::default()
    })
    .unwrap()
    .ticket
    .id
}

fn ticket_ids(m: &Machine) -> Vec<String> {
    m.human()
        .list(&ListFilter {
            all: true,
            ..Default::default()
        })
        .unwrap()
        .tickets
        .into_iter()
        .map(|t| t.id)
        .collect()
}

/// One random write on machine `m`. Rule refusals (a claim held elsewhere, a stale guard) are
/// fine; anything else is a bug.
fn random_write(m: &Machine, rng: &mut Rng, n: usize) {
    m.clock.advance(1 + rng.below(5000) as u64);
    let ids = ticket_ids(m);
    let mut e = m.human();
    let pick = |rng: &mut Rng| ids[rng.below(ids.len())].clone();
    let r: Result<()> = if ids.len() < 2 || rng.below(5) == 0 {
        e.create(&CreateRequest {
            title: format!("{} #{n}", m.name),
            priority: Some(rng.below(5) as i64),
            ..Default::default()
        })
        .map(|_| ())
    } else {
        match rng.below(6) {
            0 => e
                .update(&UpdateRequest {
                    id: pick(rng),
                    priority: Some(rng.below(5) as i64),
                    ..Default::default()
                })
                .map(|_| ()),
            1 => e
                .update(&UpdateRequest {
                    id: pick(rng),
                    title: Some(format!("renamed on {} #{n}", m.name)),
                    ..Default::default()
                })
                .map(|_| ()),
            2 => e
                .update(&UpdateRequest {
                    id: pick(rng),
                    status: Some(["todo", "in_progress", "review"][rng.below(3)].into()),
                    ..Default::default()
                })
                .map(|_| ()),
            3 => e
                .update(&UpdateRequest {
                    id: pick(rng),
                    labels: vec![SetEdit::parse(&format!("+l{}", rng.below(4)))],
                    ..Default::default()
                })
                .map(|_| ()),
            4 => e
                .comment(&pick(rng), &format!("note from {} #{n}", m.name), None)
                .map(|_| ()),
            _ => {
                let mut agent = m.agent("bot", &format!("s{}", rng.below(2)));
                agent
                    .claim(&ClaimRequest {
                        id: pick(rng),
                        ..Default::default()
                    })
                    .map(|_| ())
            }
        }
    };
    if let Err(err) = r {
        assert!(
            matches!(
                err.code,
                ErrorCode::Claimed | ErrorCode::Stale | ErrorCode::HumanOnly | ErrorCode::Deleted
            ),
            "unexpected error on {}: {err:?}",
            m.name
        );
    }
}

#[test]
fn three_machines_random_edits_converge() {
    let w = World::new("sha1");
    let ms = w.branch_machines(&["m1", "m2", "m3"]);
    // m3's clock is an hour behind; HLCs follow the furthest clock, so it still converges.
    ms[2].clock.rewind(3_600_000);
    let mut rng = Rng::new(0x5eed_1234);
    let mut n = 0;
    for _round in 0..4 {
        for m in &ms {
            for _ in 0..1 + rng.below(3) {
                n += 1;
                random_write(m, &mut rng, n);
            }
        }
        let mut order: Vec<usize> = (0..ms.len()).collect();
        rng.shuffle(&mut order);
        for i in order.into_iter().take(2 + rng.below(2)) {
            let r = ms[i].sync().unwrap();
            assert_eq!(r.status, SyncStatus::Ok, "{r:?}");
        }
    }
    for _ in 0..2 {
        for m in &ms {
            m.sync().unwrap();
        }
    }
    assert_converged(&ms);
    // The same conflicts, with the same IDs, everywhere.
    let ids = |m: &Machine| -> Vec<String> {
        m.human()
            .conflicts(&ConflictFilter {
                all: true,
                ..Default::default()
            })
            .unwrap()
            .into_iter()
            .map(|c| c.id)
            .collect()
    };
    let first = ids(&ms[0]);
    for m in &ms[1..] {
        assert_eq!(ids(m), first);
    }
}

#[test]
fn a_double_claim_across_machines_ends_with_the_earliest() {
    let w = World::new("sha1");
    let ms = w.branch_machines(&["a", "b"]);
    let (a, b) = (&ms[0], &ms[1]);
    let id = create(&mut a.human(), "Contested");
    a.sync().unwrap();
    b.sync().unwrap();
    a.sync().unwrap();

    // Both claim while offline; A's clock is earlier.
    a.clock.advance(1_000);
    b.clock.advance(2_000);
    let mut ag_a = a.agent("claude", "aaaa1111");
    let ca = ag_a
        .claim(&ClaimRequest {
            id: id.clone(),
            ..Default::default()
        })
        .unwrap();
    assert!(ca.local_until_sync);
    drop(ag_a);
    let mut ag_b = b.agent("claude", "bbbb2222");
    let cb = ag_b
        .claim(&ClaimRequest {
            id: id.clone(),
            ..Default::default()
        })
        .unwrap();
    let mut session = SessionState::new(ag_b.actor_id());
    session.record_claim(&id, cb.write.rev.as_deref().unwrap(), cb.lease_s);
    ag_b.collect_notices(&mut session).unwrap();

    a.sync().unwrap();
    let rb = b.sync().unwrap();
    assert_eq!(
        rb.claims_lost,
        vec![ClaimLost {
            ticket: id.clone(),
            actor: "b/claude#bbbb2222".into(),
            winner: Some("a/claude#aaaa1111".into()),
        }],
        "{rb:?}"
    );
    assert!(rb.new_conflicts.iter().any(|c| c.kind == "claim"));
    // The losing session is told, with the reason.
    ag_b.refresh().unwrap();
    let notices = ag_b.collect_notices(&mut session).unwrap();
    let lost = notices
        .iter()
        .find(|n| n.kind == "claim_lost")
        .expect("claim_lost");
    assert_eq!(lost.reason.as_deref(), Some("earlier_claim"));
    assert_eq!(lost.actor.as_deref(), Some("a/claude#aaaa1111"));

    a.sync().unwrap();
    for m in [a, b] {
        let t = m.human().ticket(&id).unwrap();
        assert_eq!(t.ticket.claim.unwrap().actor, "a/claude#aaaa1111");
    }
    assert_converged(&ms);
}

#[test]
fn a_cycle_made_on_two_machines_shows_in_both_inboxes() {
    let w = World::new("sha1");
    let ms = w.branch_machines(&["a", "b"]);
    let (a, b) = (&ms[0], &ms[1]);
    let x = create(&mut a.human(), "X");
    let y = create(&mut a.human(), "Y");
    a.sync().unwrap();
    b.sync().unwrap();
    a.human()
        .update(&UpdateRequest {
            id: x.clone(),
            deps: vec![SetEdit::parse(&format!("+{y}"))],
            ..Default::default()
        })
        .unwrap();
    b.human()
        .update(&UpdateRequest {
            id: y.clone(),
            deps: vec![SetEdit::parse(&format!("+{x}"))],
            ..Default::default()
        })
        .unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    a.sync().unwrap();
    for m in [a, b] {
        let inbox = m.human().inbox().unwrap();
        assert!(
            inbox.conflicts.iter().any(|c| c.kind == "cycle"),
            "{:?}",
            inbox.conflicts
        );
    }
    assert_converged(&ms);
}

#[test]
fn machines_syncing_at_the_same_time_converge() {
    let w = World::new("sha1");
    let ms = w.branch_machines(&["t1", "t2", "t3"]);
    for m in &ms {
        m.sync().unwrap();
    }
    let handles: Vec<_> = ms
        .iter()
        .cloned()
        .map(|m| {
            std::thread::spawn(move || {
                let mut retried = 0;
                for i in 0..4 {
                    m.clock.advance(1_000);
                    create(&mut m.human(), &format!("{} #{i}", m.name));
                    match m.sync() {
                        Ok(r) => retried += r.attempts.saturating_sub(1),
                        // Five rejected pushes in a row: the next sync finishes the job.
                        Err(e) => assert_eq!(e.code, ErrorCode::Sync, "{e}"),
                    }
                }
                retried
            })
        })
        .collect();
    let retried: u32 = handles.into_iter().map(|h| h.join().unwrap()).sum();
    for _ in 0..2 {
        for m in &ms {
            m.sync().unwrap();
        }
    }
    assert_converged(&ms);
    assert_eq!(ticket_ids(&ms[0]).len(), 12);
    eprintln!("pushes retried after a rejection: {retried}");
}
