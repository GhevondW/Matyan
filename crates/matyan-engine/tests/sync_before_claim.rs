//! `sync_before_claim` (mcp.md section 3.5; runtime.md section 14): with the setting, a claim
//! syncs first (so a claim pushed by another machine is respected) and pushes right after; a
//! failed or refused sync never blocks the claim.

#[path = "common/machines.rs"]
mod machines;

use machines::{BRANCH, Machine, World};
use matyan_engine::*;
use serde_json::json;

fn create(e: &mut Engine, title: &str) -> String {
    e.create(&CreateRequest {
        title: title.into(),
        ..Default::default()
    })
    .unwrap()
    .ticket
    .id
}

/// Two synced machines with one ticket, and the setting as given.
fn setup(w: &World, on: bool) -> (Vec<Machine>, String) {
    let ms = w.branch_machines(&["a", "b"]);
    let id = create(&mut ms[0].human(), "Contested");
    if on {
        ms[0]
            .human()
            .config_set("sync_before_claim", json!(true))
            .unwrap();
    }
    ms[0].sync().unwrap();
    ms[1].sync().unwrap();
    ms[0].sync().unwrap();
    (ms, id)
}

fn claim(m: &Machine, session: &str, id: &str) -> Result<ClaimResult> {
    m.agent("claude", session).claim(&ClaimRequest {
        id: id.into(),
        ..Default::default()
    })
}

#[test]
fn with_the_setting_a_claim_pushed_elsewhere_is_respected() {
    let w = World::new("sha1");
    let (ms, id) = setup(&w, true);
    let (a, b) = (&ms[0], &ms[1]);
    a.clock.advance(1_000);
    b.clock.advance(2_000);
    let r = claim(a, "aaaa1111", &id).unwrap();
    let s = r.sync.as_ref().expect("the syncs ran");
    assert!(s.pushed);
    assert!(s.failed.is_none());
    assert!(!r.local_until_sync);
    let text = compact::claim(&compact::View::new("a/claude#aaaa1111", 0), &r);
    assert!(
        text.ends_with("sync: received 0 changes; claim pushed"),
        "{text}"
    );
    assert!(!text.contains("local until sync"), "{text}");

    // B syncs before deciding, sees A's claim and is refused.
    let err = claim(b, "bbbb2222", &id).unwrap_err();
    assert_eq!(err.code, ErrorCode::Claimed, "{err}");
    assert!(err.message.contains("a/claude#aaaa1111"), "{}", err.message);

    // next with claim also syncs around the claim.
    let other = create(&mut b.human(), "Free");
    b.sync().unwrap();
    let n = a
        .agent("claude", "aaaa1111")
        .next_claim(&NextClaimRequest::default())
        .unwrap();
    let c = n.claim.expect("claimed");
    assert_eq!(c.ticket.id, other);
    assert!(c.sync.as_ref().unwrap().received >= 1);
    assert!(c.sync.as_ref().unwrap().pushed);
}

#[test]
fn without_the_setting_both_claims_are_written_and_the_earlier_wins() {
    let w = World::new("sha1");
    let (ms, id) = setup(&w, false);
    let (a, b) = (&ms[0], &ms[1]);
    a.clock.advance(1_000);
    b.clock.advance(2_000);
    let ra = claim(a, "aaaa1111", &id).unwrap();
    assert!(ra.sync.is_none());
    assert!(ra.local_until_sync);
    claim(b, "bbbb2222", &id).unwrap();
    a.sync().unwrap();
    let r = b.sync().unwrap();
    assert!(r.new_conflicts.iter().any(|c| c.kind == "claim"));
    a.sync().unwrap();
    for m in [a, b] {
        let t = m.human().ticket(&id).unwrap();
        assert_eq!(t.ticket.claim.unwrap().actor, "a/claude#aaaa1111");
    }
}

#[test]
fn with_the_network_down_the_claim_goes_ahead_locally() {
    let w = World::new("sha1");
    let (ms, id) = setup(&w, true);
    let b = &ms[1];
    std::fs::rename(&w.code_remote, w.root.join("gone.git")).unwrap();
    let mut e = b.agent("claude", "bbbb2222");
    let r = e
        .claim(&ClaimRequest {
            id: id.clone(),
            ..Default::default()
        })
        .unwrap();
    let s = r.sync.as_ref().unwrap();
    assert!(s.failed.is_some());
    assert!(!s.pushed);
    assert!(r.local_until_sync);
    let warnings = e.take_warnings();
    let n = warnings
        .iter()
        .find(|w| w.kind == "sync_failed")
        .expect("sync_failed");
    assert!(
        n.message
            .ends_with("your claim is local only until the next sync."),
        "{}",
        n.message
    );
    assert_eq!(
        compact::claim(&compact::View::new("x", 0), &r)
            .lines()
            .last()
            .unwrap(),
        "sync: received 0 changes; claim not pushed"
    );
}

#[test]
fn with_refused_remote_data_the_claim_goes_ahead_locally() {
    let w = World::new("sha1");
    let (ms, id) = setup(&w, true);
    let b = &ms[1];
    // Tamper with the remote: modify a change file.
    let t = w.root.join("tamper");
    w.git(
        &w.root,
        &[
            "clone",
            "-q",
            "-b",
            BRANCH,
            w.code_remote.to_str().unwrap(),
            t.to_str().unwrap(),
        ],
    );
    let month = std::fs::read_dir(t.join("ops"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let file = std::fs::read_dir(&month)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut bytes = std::fs::read(&file).unwrap();
    bytes.insert(1, b' ');
    std::fs::write(&file, bytes).unwrap();
    w.git(&t, &["commit", "-q", "-am", "tamper"]);
    w.git(&t, &["push", "-q", "origin", BRANCH]);

    let mut e = b.agent("claude", "bbbb2222");
    let r = e
        .claim(&ClaimRequest {
            id: id.clone(),
            ..Default::default()
        })
        .unwrap();
    let s = r.sync.as_ref().unwrap();
    assert!(s.refused);
    assert!(!s.pushed);
    assert!(e.take_warnings().iter().any(|w| w.kind == "sync_refused"));
    let t = e.ticket(&id).unwrap();
    assert_eq!(t.ticket.claim.unwrap().actor, "b/claude#bbbb2222");
}
