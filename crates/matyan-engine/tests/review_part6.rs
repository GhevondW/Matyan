//! Regression tests from the review of the engine's write path (ticket mt-mfad4): conflict
//! resolution choices (mcp.md 3.7), the release rule and human-only statuses (mcp.md 3.3 and
//! 3.4), automatic renewal, `config set` validation (cli.md 6.22), notices after an index
//! rebuild (mcp.md 4.5) and cycle conflicts (format.md 8.9).

mod common;

use std::collections::BTreeMap;

use common::Fixture;
use matyan_core::validate::encode_valid;
use matyan_core::{Actor, ActorKind, Change, Hlc, Op, ReplicaId, TicketId};
use matyan_engine::*;
use serde_json::{Value, json};

const OTHER: &str = "zz0ther0rep";
const THIRD: &str = "zz7hird0rep";
const MIN: u64 = 60_000;

fn bob() -> Actor {
    Actor {
        kind: ActorKind::Human,
        name: "bob".into(),
        machine: "desk".into(),
        model: None,
        session: None,
        extra: BTreeMap::new(),
    }
}

/// Writes a change by `desk/bob` from `replica` into the data dir, as a sync would.
fn drop_change_from(
    f: &Fixture,
    replica: &str,
    hlc: Hlc,
    seen: BTreeMap<ReplicaId, Hlc>,
    ops: Vec<Op>,
) -> String {
    let change = Change {
        v: 1,
        hlc,
        replica: ReplicaId::parse(replica).unwrap(),
        actor: bob(),
        seen,
        ops,
        extra: BTreeMap::new(),
    };
    let (rel, bytes, record) = encode_valid(&change).unwrap();
    matyan_store::changes::write_change(&f.data_dir(), &rel, &bytes).unwrap();
    record.id.to_string()
}

fn drop_change(f: &Fixture, hlc: Hlc, seen: BTreeMap<ReplicaId, Hlc>, ops: Vec<Op>) -> String {
    drop_change_from(f, OTHER, hlc, seen, ops)
}

fn hlc_of(rev: &str) -> Hlc {
    rev.parse().unwrap()
}

fn create(e: &mut Engine, title: &str) -> String {
    e.create(&CreateRequest {
        title: title.into(),
        ..Default::default()
    })
    .unwrap()
    .ticket
    .id
}

fn claim(e: &mut Engine, id: &str, lease_s: u32) -> ClaimResult {
    e.claim(&ClaimRequest {
        id: id.into(),
        lease_s: Some(lease_s),
        ..Default::default()
    })
    .unwrap()
}

/// The ops of the newest change file.
fn newest_ops(f: &Fixture) -> Vec<Value> {
    f.change_files()
        .into_iter()
        .map(|(_, v)| v)
        .max_by_key(|v| v["hlc"].as_str().unwrap().parse::<Hlc>().unwrap())
        .unwrap()["ops"]
        .as_array()
        .unwrap()
        .clone()
}

/// A ticket whose priority was set to 3 here and, concurrently, to 1 on the other replica
/// (which saw the ticket's creation but not our change); 1 stands. Returns (ticket, conflict).
fn field_conflict(f: &Fixture, e: &mut Engine, title: &str) -> (String, String) {
    let c = e
        .create(&CreateRequest {
            title: title.into(),
            ..Default::default()
        })
        .unwrap();
    let id = c.ticket.id.clone();
    let created = hlc_of(c.ticket.rev.as_deref().unwrap());
    let ours = e
        .update(&UpdateRequest {
            id: id.clone(),
            priority: Some(3),
            ..Default::default()
        })
        .unwrap();
    let our_hlc = hlc_of(ours.write.rev.as_deref().unwrap());
    let me = e.replica_id().unwrap().clone();
    drop_change(
        f,
        Hlc::new(our_hlc.wall_ms + 10, 0),
        BTreeMap::from([(me, created)]),
        vec![Op::Set {
            ticket: TicketId::parse(&id).unwrap(),
            field: "priority".into(),
            value: json!(1),
        }],
    );
    let t = e.ticket(&id).unwrap();
    let cf = t
        .conflicts
        .iter()
        .find(|c| c.kind == "field")
        .expect("field conflict")
        .clone();
    assert!(cf.candidates[0].ours && !cf.candidates[1].ours);
    assert_eq!(t.ticket.priority, Some(1));
    (id, cf.id)
}

/// Two conflicts on one ticket here (priority, description) against the other replica, which
/// saw only the ticket's creation. Returns (ticket, priority conflict, description conflict).
fn two_conflicts(f: &Fixture, e: &mut Engine) -> (String, String, String) {
    let c = e
        .create(&CreateRequest {
            title: "Two conflicts".into(),
            description: Some("Intro\n- [ ] skew warning in doctor and status\nEnd\n".into()),
            ..Default::default()
        })
        .unwrap();
    let id = c.ticket.id.clone();
    let created = hlc_of(c.ticket.rev.as_deref().unwrap());
    let created_change = matyan_core::ChangeId::parse(c.write.change.as_deref().unwrap()).unwrap();
    let ours = e
        .update(&UpdateRequest {
            id: id.clone(),
            priority: Some(3),
            description: Some(DescriptionEdit::Replace {
                text: "Intro\n- [x] skew warning in doctor and status\nEnd\n".into(),
                base: None,
            }),
            ..Default::default()
        })
        .unwrap();
    let our_hlc = hlc_of(ours.write.rev.as_deref().unwrap());
    let me = e.replica_id().unwrap().clone();
    let tid = TicketId::parse(&id).unwrap();
    drop_change(
        f,
        Hlc::new(our_hlc.wall_ms + 10, 0),
        BTreeMap::from([(me, created)]),
        vec![
            Op::Set {
                ticket: tid.clone(),
                field: "priority".into(),
                value: json!(1),
            },
            Op::Desc {
                ticket: tid,
                base: Some(created_change),
                text: "Intro\n- [ ] skew warning in doctor only\nEnd\n".into(),
            },
        ],
    );
    let t = e.ticket(&id).unwrap();
    let find = |kind: &str| {
        t.conflicts
            .iter()
            .find(|c| c.kind == kind)
            .unwrap_or_else(|| panic!("no {kind} conflict: {:?}", t.conflicts))
            .id
            .clone()
    };
    (id.clone(), find("field"), find("desc"))
}

/// A ticket deleted here and, concurrently, retitled on the other replica, which saw only its
/// creation. Returns (ticket, delete conflict, HLC of our delete).
fn delete_conflict(f: &Fixture, e: &mut Engine, title: &str) -> (String, String, Hlc) {
    let c = e
        .create(&CreateRequest {
            title: title.into(),
            ..Default::default()
        })
        .unwrap();
    let id = c.ticket.id.clone();
    let created = hlc_of(c.ticket.rev.as_deref().unwrap());
    let ours = e
        .update(&UpdateRequest {
            id: id.clone(),
            deleted: Some(true),
            ..Default::default()
        })
        .unwrap();
    let our_hlc = hlc_of(ours.write.rev.as_deref().unwrap());
    let me = e.replica_id().unwrap().clone();
    drop_change(
        f,
        Hlc::new(our_hlc.wall_ms + 10, 0),
        BTreeMap::from([(me, created)]),
        vec![Op::Set {
            ticket: TicketId::parse(&id).unwrap(),
            field: "title".into(),
            value: json!("Edited elsewhere"),
        }],
    );
    let t = e.ticket(&id).unwrap();
    assert!(t.ticket.deleted);
    let cf = t
        .conflicts
        .iter()
        .find(|c| c.kind == "delete")
        .expect("delete conflict")
        .clone();
    (id, cf.id, our_hlc)
}

// ----- conflict resolution (mcp.md 3.7) ------------------------------------------------------

#[test]
fn resolve_delete_settles_a_conflict_on_a_ticket_that_is_deleted_already() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let (id, cf, _) = delete_conflict(&f, &mut e, "Deleted here");
    // `matyan resolve <cf> --delete`: the ticket stays deleted and the conflict is resolved.
    let w = e
        .resolve_conflicts(std::slice::from_ref(&cf), Choice::Edit, None, None, true)
        .unwrap();
    assert_eq!(w[0].write.resolved[0].choice, "edit");
    assert!(e.conflict(&cf).unwrap().resolved);
    assert!(e.ticket(&id).unwrap().ticket.deleted);
    // Without a resolution, deleting a deleted ticket is still E_DELETED (mcp.md 5.7).
    let err = e
        .update(&UpdateRequest {
            id: id.clone(),
            deleted: Some(true),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Deleted);
}

#[test]
fn a_candidate_choice_with_the_same_change_in_the_call_is_refused() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    // delete: ours (the delete) together with a restore in the same call.
    let (id, cf, _) = delete_conflict(&f, &mut e, "Pick and restore");
    let err = e
        .update(&UpdateRequest {
            id: id.clone(),
            deleted: Some(false),
            resolve: vec![cf.clone()],
            choice: Some(Choice::Ours),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Arg, "{}", err.message);
    // A candidate that agrees with the call's `deleted` (the TUI's `D` next to a pick) writes
    // no second `set deleted`.
    let r = e
        .update(&UpdateRequest {
            id: id.clone(),
            deleted: Some(true),
            resolve: vec![cf.clone()],
            choice: Some(Choice::Ours),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.write.resolved[0].effect, "stays deleted");
    assert!(e.conflict(&cf).unwrap().resolved);
    assert!(
        newest_ops(&f)
            .iter()
            .all(|o| o["t"] != "set" || o["field"] != "deleted"),
        "{:?}",
        newest_ops(&f)
    );
    // desc: a candidate's version together with a new description.
    let (id2, _cf_priority, cf_desc) = two_conflicts(&f, &mut e);
    let err = e
        .update(&UpdateRequest {
            id: id2.clone(),
            description: Some(DescriptionEdit::Append("more".into())),
            resolve: vec![cf_desc.clone()],
            choice: Some(Choice::Theirs),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Arg, "{}", err.message);
}

/// The call sets the conflict's field to the value it has now, so it writes no `set` for it;
/// taking a candidate in the same call still contradicts it.
#[test]
fn a_candidate_choice_with_the_field_set_to_its_current_value_is_refused() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let (id, cf) = field_conflict(&f, &mut e, "Current value and ours");
    let err = e
        .update(&UpdateRequest {
            id: id.clone(),
            priority: Some(1),
            resolve: vec![cf.clone()],
            choice: Some(Choice::Ours),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Arg, "{}", err.message);
    assert_eq!(e.ticket(&id).unwrap().ticket.priority, Some(1));
    assert!(!e.conflict(&cf).unwrap().resolved);
}

#[test]
fn edit_with_the_value_already_current_resolves() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let (id, cf) = field_conflict(&f, &mut e, "Set the current value");
    // The later write (1) stands; `resolve --set 1` writes no `set` but resolves.
    let w = e
        .resolve_conflicts(
            std::slice::from_ref(&cf),
            Choice::Edit,
            None,
            Some(json!(1)),
            false,
        )
        .unwrap();
    assert_eq!(w[0].write.resolved[0].choice, "edit");
    assert_eq!(w[0].write.unchanged, vec!["priority".to_string()]);
    assert!(e.conflict(&cf).unwrap().resolved);
    assert_eq!(e.ticket(&id).unwrap().ticket.priority, Some(1));
}

/// A delete conflict on a ticket that is not deleted now (a third replica restored it, having
/// seen the delete but not the concurrent edit): `edit` with `deleted: false`, the value it
/// has, sets `deleted` (mcp.md 3.7) and resolves.
#[test]
fn edit_on_a_delete_conflict_with_deleted_as_it_is_resolves() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let (id, cf, our_delete) = delete_conflict(&f, &mut e, "Restored elsewhere");
    let me = e.replica_id().unwrap().clone();
    drop_change_from(
        &f,
        THIRD,
        Hlc::new(our_delete.wall_ms + 20, 0),
        BTreeMap::from([(me, our_delete)]),
        vec![Op::Set {
            ticket: TicketId::parse(&id).unwrap(),
            field: "deleted".into(),
            value: json!(false),
        }],
    );
    let t = e.ticket(&id).unwrap();
    assert!(!t.ticket.deleted);
    let open: Vec<_> = t.conflicts.iter().filter(|c| !c.resolved).collect();
    assert!(open.iter().any(|c| c.id == cf), "{:?}", t.conflicts);
    let r = e
        .update(&UpdateRequest {
            id: id.clone(),
            deleted: Some(false),
            resolve: vec![cf.clone()],
            choice: Some(Choice::Edit),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.write.resolved[0].choice, "edit");
    assert_eq!(r.write.unchanged, vec!["deleted".to_string()]);
    assert!(e.conflict(&cf).unwrap().resolved);
    assert!(!e.ticket(&id).unwrap().ticket.deleted);
}

// ----- claims, the release rule and human-only statuses (mcp.md 3.3, 3.4) --------------------

/// A forced release in an update that also gives the status keeps that status, also when it is
/// the current one (no `set` written for it): the release rule applies only when the update
/// sets no status.
#[test]
fn a_forced_release_keeps_a_status_the_call_gives() {
    let f = Fixture::dir_mode();
    let mut human = f.human();
    let x = create(&mut human, "Keep it in progress");
    let mut agent = f.agent("claude-code", "s1");
    claim(&mut agent, &x, 1800);
    assert_eq!(
        human.ticket(&x).unwrap().ticket.status.as_deref(),
        Some("in_progress")
    );
    let r = human
        .update(&UpdateRequest {
            id: x.clone(),
            status: Some("in_progress".into()),
            release_force: true,
            ..Default::default()
        })
        .unwrap();
    let t = r.ticket.unwrap();
    assert_eq!(t.status.as_deref(), Some("in_progress"), "{:?}", r.write);
    assert!(t.claim.is_none(), "{:?}", t.claim);
}

/// The release rule writes `set status` to `default_status`; when that is human-only, an
/// agent's release refuses it (mcp.md 3.3: every path that writes a status) and writes
/// nothing. With a status of its own, the release goes ahead.
#[test]
fn the_release_rule_does_not_set_a_human_only_status_for_an_agent() {
    let f = Fixture::dir_mode();
    let mut human = f.human();
    let x = create(&mut human, "Back to todo is the human's call");
    human.config_set("human_only", json!(["todo"])).unwrap();
    let mut agent = f.agent("claude-code", "s1");
    claim(&mut agent, &x, 1800);
    let err = agent
        .release(&ReleaseRequest {
            id: x.clone(),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::HumanOnly, "{}", err.message);
    let err = agent
        .handoff(&HandoffRequest {
            id: x.clone(),
            body: "Done: a. Next: b.".into(),
            release: true,
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::HumanOnly, "{}", err.message);
    // Nothing was written: still held and in progress.
    let t = agent.ticket(&x).unwrap();
    assert_eq!(t.ticket.status.as_deref(), Some("in_progress"));
    assert!(t.ticket.claim.as_ref().unwrap().active);
    assert!(t.notes.iter().all(|n| n.kind != "handoff"));
    let r = agent
        .release(&ReleaseRequest {
            id: x.clone(),
            status: Some("review".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.ticket.status.as_deref(), Some("review"));
    assert!(r.ticket.claim.is_none());
}

/// Automatic renewal (mcp.md 3.4) applies to a ticket this session holds in the fold, also when
/// its lease ran out with no successor: the write renews it, as `claim` would.
#[test]
fn a_write_renews_a_claim_whose_lease_ran_out_with_no_successor() {
    let f = Fixture::dir_mode();
    let mut s1 = f.agent("claude-code", "s1");
    let x = create(&mut s1, "Long build");
    claim(&mut s1, &x, 600);
    f.clock.advance(11 * MIN);
    assert!(!s1.ticket(&x).unwrap().ticket.claim.unwrap().active);
    s1.comment(&x, "still on it", Some("worklog")).unwrap();
    let c = s1.ticket(&x).unwrap().ticket.claim.unwrap();
    assert!(c.active, "{c:?}");
    assert_eq!(c.actor, "laptop/claude-code#s1");
    assert_eq!(c.expires_ms, f.clock.now_ms() + 600 * 1000);
    // Once someone else holds it, a write by the old holder renews nothing.
    f.clock.advance(11 * MIN);
    let mut other = f.agent("codex", "c1");
    claim(&mut other, &x, 600);
    s1.comment(&x, "back", None).unwrap();
    assert_eq!(
        s1.ticket(&x).unwrap().ticket.claim.unwrap().actor,
        "laptop/codex#c1"
    );
}

// ----- config set (cli.md 6.22) ---------------------------------------------------------------

/// `config set` runs the status part of doctor's `config` check for the key it writes:
/// `default_status` and `human_only` must name statuses. A new `statuses` list that drops one
/// is written with a warning, so statuses can be renamed one key at a time.
#[test]
fn config_set_refuses_status_names_that_are_not_statuses() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let err = e.config_set("default_status", json!("bogus")).unwrap_err();
    assert_eq!(err.code, ErrorCode::Arg);
    assert!(
        err.message.contains("default_status bogus is not a status"),
        "{}",
        err.message
    );
    assert_eq!(
        e.config_set("human_only", json!(["done", "nope"]))
            .unwrap_err()
            .code,
        ErrorCode::Arg
    );
    // Nothing was written: creating with the default status still works.
    create(&mut e, "Still todo");

    e.take_warnings();
    e.config_set(
        "statuses",
        json!([
            {"name": "open", "category": "todo"},
            {"name": "closed", "category": "done"}
        ]),
    )
    .unwrap();
    let w = e.take_warnings();
    assert!(
        w.iter()
            .any(|w| w.kind == "config" && w.message.contains("default_status todo")),
        "{w:?}"
    );
    e.config_set("default_status", json!("open")).unwrap();
    assert!(e.take_warnings().iter().all(|w| w.kind != "config"));
    assert_eq!(e.list(&ListFilter::default()).unwrap().tickets.len(), 1);
}

// ----- notices (mcp.md 4.5) -------------------------------------------------------------------

fn kinds(ns: &[Notice]) -> Vec<String> {
    ns.iter()
        .map(|n| format!("{} {}", n.kind, n.subject.clone().unwrap_or_default()))
        .collect()
}

/// After an index rebuild every change has a new `seq`; the next call must not report the
/// held ticket's whole history as `changed`. Changes after the rebuild are reported again.
#[test]
fn an_index_rebuild_does_not_replay_old_changes_as_notices() {
    let f = Fixture::dir_mode();
    let mut human = f.human();
    let x = create(&mut human, "Held through a rebuild");
    human
        .update(&UpdateRequest {
            id: x.clone(),
            priority: Some(0),
            ..Default::default()
        })
        .unwrap();
    let mut s1 = f.agent("claude-code", "s1");
    let mut session = SessionState::new(s1.actor_id());
    s1.collect_notices(&mut session).unwrap();
    let r = claim(&mut s1, &x, 1800);
    session.record_claim(&x, &r.ticket.claim.unwrap().since, 1800);
    assert!(s1.collect_notices(&mut session).unwrap().is_empty());

    human
        .doctor(DoctorOptions {
            rebuild: true,
            ..Default::default()
        })
        .unwrap();
    s1.list(&ListFilter::default()).unwrap();
    let ns = s1.collect_notices(&mut session).unwrap();
    assert!(ns.is_empty(), "{:?}", kinds(&ns));

    human.comment(&x, "After the rebuild.", None).unwrap();
    let ns = s1.collect_notices(&mut session).unwrap();
    assert_eq!(kinds(&ns), [format!("changed {x}")]);
    assert_eq!(ns[0].items, ["comment \"After the rebuild.\""]);
}

// ----- cycles (format.md 8.9) -----------------------------------------------------------------

/// A cycle conflict belongs to every ticket of its strongly connected component, also to one
/// that the shortest cycle shown in its C-line leaves out. Needs the `read.rs` change reported
/// with mt-mfad4 (match tickets with `Cycle::involves`); `derived.rs` is covered by its unit
/// test.
#[test]
#[ignore = "needs the read.rs change reported by review part 6 (mt-mfad4)"]
fn a_cycle_conflict_counts_on_every_ticket_of_its_component() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let [a, b, c] = ["mt-aaaa1", "mt-aaaa2", "mt-aaaa3"].map(|s| TicketId::parse(s).unwrap());
    let mut ops = Vec::new();
    for t in [&a, &b, &c] {
        ops.push(Op::Create { ticket: t.clone() });
        ops.push(Op::Set {
            ticket: t.clone(),
            field: "title".into(),
            value: json!(format!("Ticket {t}")),
        });
    }
    // a <-> b <-> c: one component; the shortest cycle through a is a -> b -> a.
    for (from, to) in [(&a, &b), (&b, &a), (&b, &c), (&c, &b)] {
        ops.push(Op::Add {
            ticket: from.clone(),
            field: "deps".into(),
            value: to.to_string(),
        });
    }
    drop_change(&f, Hlc::new(e.now_ms(), 0), BTreeMap::new(), ops);
    let cycles = e
        .conflicts(&ConflictFilter {
            kinds: vec!["cycle".into()],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(cycles.len(), 1, "{cycles:?}");
    for t in [&a, &b, &c] {
        let full = e.ticket(t.as_str()).unwrap();
        assert_eq!(full.ticket.open_conflicts, 1, "{t}");
        let mine = e
            .conflicts(&ConflictFilter {
                ticket: Some(t.to_string()),
                kinds: vec!["cycle".into()],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(mine.len(), 1, "{t}");
    }
}
