//! Claims with the test clock (T-0062, format.md 8.6, mcp.md 3.4): leases that run out at
//! query time, renewal, automatic renewal, takeover from an earlier session, force release,
//! and the `claim_lost` / `lease_expired` / `changed` notices of a session, each once.

mod common;

use common::Fixture;
use matyan_engine::*;

const MIN: u64 = 60_000;

fn create(e: &mut Engine, title: &str) -> String {
    e.create(&CreateRequest {
        title: title.into(),
        ..Default::default()
    })
    .unwrap()
    .ticket
    .id
}

fn claim(e: &mut Engine, id: &str, lease_s: u32) -> Result<ClaimResult> {
    e.claim(&ClaimRequest {
        id: id.into(),
        lease_s: Some(lease_s),
        ..Default::default()
    })
}

fn kinds(ns: &[Notice]) -> Vec<String> {
    ns.iter()
        .map(|n| format!("{} {}", n.kind, n.subject.clone().unwrap_or_default()))
        .collect()
}

#[test]
fn a_lease_runs_out_at_query_time_and_renewal_extends_it() {
    let f = Fixture::dir_mode();
    let mut s1 = f.agent("claude-code", "s1");
    let x = create(&mut s1, "Leased");
    let r = claim(&mut s1, &x, 600).unwrap();
    assert_eq!(r.claim, ClaimKind::Claimed);
    assert_eq!(r.lease_s, 600);
    assert!(r.ticket.claim.as_ref().unwrap().active);
    // 9 minutes later it still holds; another agent is refused.
    f.clock.advance(9 * MIN);
    let mut other = f.agent("codex", "c1");
    let err = claim(&mut other, &x, 600).unwrap_err();
    assert_eq!(err.code, ErrorCode::Claimed);
    assert!(err.message.contains("(lease 1m left)"), "{}", err.message);
    // A renewal restarts the lease from now.
    let r = claim(&mut s1, &x, 600).unwrap();
    assert_eq!(r.claim, ClaimKind::Renewed);
    f.clock.advance(9 * MIN);
    assert!(other.ticket(&x).unwrap().ticket.claim.unwrap().active);
    // Then it runs out: nothing is written, the claim is just no longer active.
    f.clock.advance(2 * MIN);
    let t = other.ticket(&x).unwrap();
    assert!(!t.ticket.claim.as_ref().unwrap().active);
    assert_eq!(t.ticket.status.as_deref(), Some("in_progress"));
    // It is stale work now, and anyone may claim it without a takeover.
    let n = other.next(&NextQuery::default()).unwrap();
    assert_eq!(n.stale.len(), 1);
    assert_eq!(n.stale[0].id, x);
    let r = claim(&mut other, &x, 600).unwrap();
    assert_eq!(r.claim, ClaimKind::Claimed);
    assert_eq!(r.ticket.claim.unwrap().actor, "laptop/codex#c1");
}

#[test]
fn writes_renew_a_claim_automatically_when_less_than_half_is_left() {
    let f = Fixture::dir_mode();
    let mut s1 = f.agent("claude-code", "s1");
    let x = create(&mut s1, "Busy");
    claim(&mut s1, &x, 1200).unwrap();
    let expires = |e: &mut Engine| e.ticket(&x).unwrap().ticket.claim.unwrap().expires_ms;
    let first = expires(&mut s1);
    // With more than half left, a comment doesn't renew.
    f.clock.advance(5 * MIN);
    s1.comment(&x, "early", None).unwrap();
    assert_eq!(expires(&mut s1), first);
    // With less than half left, it does, with the same lease.
    f.clock.advance(6 * MIN);
    s1.comment(&x, "late", Some("worklog")).unwrap();
    let renewed = expires(&mut s1);
    assert_eq!(renewed, f.clock.now_ms() + 1200 * 1000);
    // Updates and handoffs without release renew too; another actor's writes don't.
    f.clock.advance(11 * MIN);
    let mut human = f.human();
    human.comment(&x, "from the human", None).unwrap();
    assert_eq!(expires(&mut s1), renewed);
    s1.handoff(&HandoffRequest {
        id: x.clone(),
        body: "Done: a. Next: b.".into(),
        ..Default::default()
    })
    .unwrap();
    assert!(expires(&mut s1) > renewed);
}

#[test]
fn takeover_from_an_earlier_session_and_force_release() {
    let f = Fixture::dir_mode();
    let mut s1 = f.agent("claude-code", "s1");
    let x = create(&mut s1, "Handed over");
    claim(&mut s1, &x, 1800).unwrap();
    let mut s1_session = SessionState::new(s1.actor_id());
    s1.collect_notices(&mut s1_session).unwrap();
    s1_session.record_claim(
        &x,
        &s1.ticket(&x).unwrap().ticket.claim.unwrap().since,
        1800,
    );

    // Another session of the same agent: E_CLAIMED, then a takeover.
    let mut s2 = f.agent("claude-code", "s2");
    assert_eq!(
        claim(&mut s2, &x, 1800).unwrap_err().code,
        ErrorCode::Claimed
    );
    let r = s2
        .claim(&ClaimRequest {
            id: x.clone(),
            takeover: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        r.claim,
        ClaimKind::TookOver {
            from: "laptop/claude-code#s1".into()
        }
    );
    // s1 is told once, with the new holder.
    let ns = s1.collect_notices(&mut s1_session).unwrap();
    assert_eq!(kinds(&ns), [format!("claim_lost {x}")]);
    assert_eq!(ns[0].actor.as_deref(), Some("laptop/claude-code#s2"));
    assert_eq!(ns[0].reason.as_deref(), Some("takeover"));
    assert!(s1.collect_notices(&mut s1_session).unwrap().is_empty());
    // s1 may not release it; another agent may not force it.
    let err = s1
        .release(&ReleaseRequest {
            id: x.clone(),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotHolder);
    let mut codex = f.agent("codex", "c1");
    let err = codex
        .release(&ReleaseRequest {
            id: x.clone(),
            force: true,
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotHolder);
    assert!(err.hint.as_deref().unwrap().contains("human"));
    // The same agent's earlier session may force it; so may the human.
    let mut s2_session = SessionState::new(s2.actor_id());
    s2.collect_notices(&mut s2_session).unwrap();
    s2_session.record_claim(
        &x,
        &s2.ticket(&x).unwrap().ticket.claim.unwrap().since,
        1800,
    );
    let r = s1
        .release(&ReleaseRequest {
            id: x.clone(),
            force: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.status.to.as_deref(), Some("todo"));
    let ns = s2.collect_notices(&mut s2_session).unwrap();
    assert_eq!(kinds(&ns), [format!("claim_lost {x}")]);
    assert_eq!(ns[0].reason.as_deref(), Some("released"));
    let mut human = f.human();
    claim(&mut codex, &x, 600).unwrap();
    let r = human
        .claim(&ClaimRequest {
            id: x.clone(),
            takeover: true,
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(r.claim, ClaimKind::TookOver { .. }));
}

#[test]
fn a_session_hears_of_a_lapsed_lease_and_of_changes_by_others() {
    let f = Fixture::dir_mode();
    let mut s1 = f.agent("claude-code", "s1");
    let x = create(&mut s1, "Watched");
    let y = create(&mut s1, "Lapses");
    let mut session = SessionState::new(s1.actor_id());
    s1.collect_notices(&mut session).unwrap();
    for t in [&x, &y] {
        let r = claim(&mut s1, t, 600).unwrap();
        session.record_claim(t, &r.ticket.claim.unwrap().since, 600);
    }
    s1.collect_notices(&mut session).unwrap();
    // The human changes X: one `changed` notice, with the items.
    let mut human = f.human();
    human
        .update(&UpdateRequest {
            id: x.clone(),
            priority: Some(0),
            ..Default::default()
        })
        .unwrap();
    human
        .comment(&x, "Wait for the schema first.", None)
        .unwrap();
    let ns = s1.collect_notices(&mut session).unwrap();
    assert_eq!(kinds(&ns), [format!("changed {x}")]);
    assert_eq!(
        ns[0].items,
        ["priority 2->0", "comment \"Wait for the schema first.\""]
    );
    assert!(s1.collect_notices(&mut session).unwrap().is_empty());
    // s1 renews X; Y's lease runs out with no successor: `lease_expired`, once.
    f.clock.advance(6 * MIN);
    claim(&mut s1, &x, 600).unwrap();
    f.clock.advance(5 * MIN);
    let ns = s1.collect_notices(&mut session).unwrap();
    assert_eq!(kinds(&ns), [format!("lease_expired {y}")]);
    assert!(ns[0].message.starts_with("your claim ran out at "));
    assert!(s1.collect_notices(&mut session).unwrap().is_empty());
    // Changes to a ticket the session no longer holds are not reported.
    human.comment(&y, "Anyone?", None).unwrap();
    assert!(s1.collect_notices(&mut session).unwrap().is_empty());
}
