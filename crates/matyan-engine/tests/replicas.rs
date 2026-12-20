//! Changes from another replica, dropped into `ops/` as a sync would: refresh picks them up,
//! concurrent writes become conflicts in the inbox, and every resolution choice works.

mod common;

use std::collections::BTreeMap;

use common::Fixture;
use matyan_core::validate::encode_valid;
use matyan_core::{Actor, ActorKind, Change, Hlc, Op, ReplicaId, TicketId};
use matyan_engine::*;
use serde_json::{Value, json};

const OTHER: &str = "zz0ther0rep";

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

/// Writes a change by `desk/bob` from replica `OTHER` into the data dir.
fn drop_change(f: &Fixture, hlc: Hlc, seen: BTreeMap<ReplicaId, Hlc>, ops: Vec<Op>) -> String {
    let change = Change {
        v: 1,
        hlc,
        replica: ReplicaId::parse(OTHER).unwrap(),
        actor: bob(),
        seen,
        ops,
        extra: BTreeMap::new(),
    };
    let (rel, bytes, record) = encode_valid(&change).unwrap();
    matyan_store::changes::write_change(&f.data_dir(), &rel, &bytes).unwrap();
    record.id.to_string()
}

fn hlc_of(rev: &str) -> Hlc {
    rev.parse().unwrap()
}

/// A ticket whose priority was set to 3 here and, concurrently, to 1 on the other replica
/// (which saw the ticket's creation but not our change). Returns (ticket, conflict ID).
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
    let inbox = e.inbox().unwrap();
    let cf = inbox
        .conflicts
        .iter()
        .find(|c| c.ticket == id)
        .unwrap_or_else(|| panic!("no conflict on {id}: {inbox:?}"))
        .clone();
    assert_eq!(cf.kind, "field");
    assert_eq!(cf.field.as_deref(), Some("priority"));
    assert_eq!(cf.candidates.len(), 2);
    assert!(cf.candidates[0].ours && !cf.candidates[1].ours);
    assert_eq!(cf.candidates[0].value, Some(json!(3)));
    assert_eq!(cf.candidates[1].value, Some(json!(1)));
    assert_eq!(cf.candidates[1].actor, "desk/bob");
    assert_eq!(cf.result.as_deref(), Some(cf.candidates[1].op.as_str()));
    // The later write stands.
    assert_eq!(e.ticket(&id).unwrap().ticket.priority, Some(1));
    (id, cf.id)
}

fn resolve(e: &mut Engine, id: &str, cf: &str, choice: Choice, pick: Option<&str>) -> UpdateResult {
    e.update(&UpdateRequest {
        id: id.into(),
        resolve: vec![cf.into()],
        choice: Some(choice),
        pick: pick.map(str::to_string),
        ..Default::default()
    })
    .unwrap()
}

#[test]
fn a_dropped_change_from_another_replica_is_ingested() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = TicketId::parse("mt-0ther").unwrap();
    drop_change(
        &f,
        Hlc::new(e.now_ms(), 0),
        BTreeMap::new(),
        vec![
            Op::Create { ticket: id.clone() },
            Op::Set {
                ticket: id.clone(),
                field: "title".into(),
                value: json!("From the desk"),
            },
        ],
    );
    let t = e.ticket("mt-0ther").unwrap();
    assert_eq!(t.ticket.title, "From the desk");
    assert_eq!(t.ticket.created.unwrap().actor, "desk/bob");
    // Our next write on that ticket names the other replica in `seen`.
    e.comment("mt-0ther", "seen it", None).unwrap();
    let newest = f
        .change_files()
        .into_iter()
        .map(|(_, v)| v)
        .filter(|v| v["replica"] != OTHER)
        .max_by_key(|v| v["hlc"].as_str().unwrap().parse::<Hlc>().unwrap())
        .unwrap();
    assert!(newest["seen"].get(OTHER).is_some(), "{newest}");
}

#[test]
fn field_conflicts_show_in_the_inbox_and_resolve_each_way() {
    let f = Fixture::dir_mode();
    let mut e = f.human();

    // keep: the state as it is (priority 1), resolve op only.
    let (id, cf) = field_conflict(&f, &mut e, "Keep");
    let r = resolve(&mut e, &id, &cf, Choice::Keep, None);
    assert_eq!(r.write.resolved[0].effect, "priority stays 1");
    assert_eq!(e.ticket(&id).unwrap().ticket.priority, Some(1));
    let c = e.conflict(&cf).unwrap();
    assert!(c.resolved);
    assert_eq!(c.resolved_by.unwrap().choice.as_deref(), Some("keep"));
    assert!(e.inbox().unwrap().conflicts.iter().all(|c| c.id != cf));

    // ours: back to 3, the resolve op names the pick.
    let (id, cf) = field_conflict(&f, &mut e, "Ours");
    let r = resolve(&mut e, &id, &cf, Choice::Ours, None);
    assert_eq!(r.write.resolved[0].effect, "priority 1->3");
    assert_eq!(e.ticket(&id).unwrap().ticket.priority, Some(3));
    let ops = newest_ops(&f);
    assert_eq!(ops[0]["t"], "set");
    assert_eq!(ops[1]["t"], "resolve");
    assert_eq!(ops[1]["choice"], "ours");
    assert!(ops[1]["pick"].is_string());

    // theirs: 1 stays.
    let (id, cf) = field_conflict(&f, &mut e, "Theirs");
    let r = resolve(&mut e, &id, &cf, Choice::Theirs, None);
    assert_eq!(r.write.resolved[0].effect, "priority stays 1");
    assert_eq!(r.write.resolved[0].choice, "theirs");

    // pick a (ours) by label.
    let (id, cf) = field_conflict(&f, &mut e, "Pick");
    let r = resolve(&mut e, &id, &cf, Choice::Ours, Some("a"));
    assert_eq!(r.write.resolved[0].choice, "ours");
    assert_eq!(e.ticket(&id).unwrap().ticket.priority, Some(3));
    // A bad label is E_CHOICE.
    let (id2, cf2) = field_conflict(&f, &mut e, "Bad pick");
    let err = e
        .update(&UpdateRequest {
            id: id2.clone(),
            resolve: vec![cf2.clone()],
            choice: Some(Choice::Ours),
            pick: Some("z".into()),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Choice);
    // ours together with setting the same field is E_ARG.
    let err = e
        .update(&UpdateRequest {
            id: id2.clone(),
            priority: Some(0),
            resolve: vec![cf2.clone()],
            choice: Some(Choice::Ours),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Arg);

    // edit: the call sets the field; choice defaults to edit when the call changes something.
    let r = e
        .update(&UpdateRequest {
            id: id2.clone(),
            priority: Some(2),
            resolve: vec![cf2.clone()],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.write.resolved[0].choice, "edit");
    assert_eq!(e.ticket(&id2).unwrap().ticket.priority, Some(2));
    // edit without setting the field is refused.
    let (id3, cf3) = field_conflict(&f, &mut e, "Edit nothing");
    let err = e
        .update(&UpdateRequest {
            id: id3.clone(),
            resolve: vec![cf3.clone()],
            choice: Some(Choice::Edit),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Arg);

    // dismiss, through the shell-style API.
    let w = e
        .resolve_conflicts(
            std::slice::from_ref(&cf3),
            Choice::Dismiss,
            None,
            None,
            false,
        )
        .unwrap();
    assert_eq!(w[0].write.resolved[0].choice, "dismiss");
    // Resolving again is skipped, not an error.
    let w = e
        .resolve_conflicts(std::slice::from_ref(&cf3), Choice::Keep, None, None, false)
        .unwrap();
    assert!(w[0].write.resolved[0].skipped);
    assert!(w[0].write.change.is_none());

    // --set (choice edit with a value) through resolve_conflicts.
    let (id4, cf4) = field_conflict(&f, &mut e, "Set");
    e.resolve_conflicts(
        std::slice::from_ref(&cf4),
        Choice::Edit,
        None,
        Some(json!(4)),
        false,
    )
    .unwrap();
    assert_eq!(e.ticket(&id4).unwrap().ticket.priority, Some(4));
    // --delete.
    let (id5, cf5) = field_conflict(&f, &mut e, "Delete");
    e.resolve_conflicts(std::slice::from_ref(&cf5), Choice::Edit, None, None, true)
        .unwrap();
    assert!(e.ticket(&id5).unwrap().ticket.deleted);
    assert!(e.conflict(&cf5).unwrap().resolved);

    // Every conflict is resolved now.
    assert!(e.conflicts(&ConflictFilter::default()).unwrap().is_empty());
    assert_eq!(
        e.conflicts(&ConflictFilter {
            all: true,
            ..Default::default()
        })
        .unwrap()
        .len(),
        8
    );
}

#[test]
fn an_informed_write_resolves_implicitly() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let (id, cf) = field_conflict(&f, &mut e, "Implicit");
    e.update(&UpdateRequest {
        id: id.clone(),
        priority: Some(0),
        ..Default::default()
    })
    .unwrap();
    let c = e.conflict(&cf).unwrap();
    assert!(c.resolved);
    assert_eq!(c.resolved_by.unwrap().choice, None);
}

#[test]
fn a_concurrent_claim_from_another_machine_is_a_claim_conflict_not_in_the_inbox() {
    let f = Fixture::dir_mode();
    let mut e = f.agent("claude-code", "s1");
    let c = e
        .create(&CreateRequest {
            title: "Contested".into(),
            ..Default::default()
        })
        .unwrap();
    let id = c.ticket.id.clone();
    let created = hlc_of(c.ticket.rev.as_deref().unwrap());
    let me = e.replica_id().unwrap().clone();
    // The other machine claims first (earlier HLC), having seen only the creation.
    let early = Hlc::new(created.wall_ms + 1, 0);
    f.clock.advance(1000);
    let ours = e
        .claim(&ClaimRequest {
            id: id.clone(),
            ..Default::default()
        })
        .unwrap();
    let mut session = SessionState::new(e.actor_id());
    session.record_claim(&id, ours.write.rev.as_deref().unwrap(), 1800);
    let _ = e.collect_notices(&mut session).unwrap();
    drop_change(
        &f,
        early,
        BTreeMap::from([(me, created)]),
        vec![Op::Claim {
            ticket: TicketId::parse(&id).unwrap(),
            lease_s: 1800,
            takeover: false,
        }],
    );
    let t = e.ticket(&id).unwrap();
    assert_eq!(t.ticket.claim.unwrap().actor, "desk/bob");
    let claim_conflicts = e
        .conflicts(&ConflictFilter {
            kinds: vec!["claim".into()],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(claim_conflicts.len(), 1);
    assert!(e.inbox().unwrap().conflicts.is_empty());
    // The session gets a claim_lost notice naming the winner.
    let notices = e.collect_notices(&mut session).unwrap();
    let lost = notices
        .iter()
        .find(|n| n.kind == "claim_lost")
        .expect("claim_lost");
    assert_eq!(lost.actor.as_deref(), Some("desk/bob"));
    assert_eq!(lost.reason.as_deref(), Some("earlier_claim"));
    // ours/theirs can't resolve a claim conflict.
    let err = e
        .update(&UpdateRequest {
            id: id.clone(),
            resolve: vec![claim_conflicts[0].id.clone()],
            choice: Some(Choice::Theirs),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Choice);
}

#[test]
fn notices_for_changes_conflicts_and_answers() {
    let f = Fixture::dir_mode();
    let mut agent = f.agent("claude-code", "s1");
    let mut alice = f.human();
    let c = agent
        .create(&CreateRequest {
            title: "Watched".into(),
            claim: true,
            ..Default::default()
        })
        .unwrap();
    let id = c.ticket.id.clone();
    let mut session = SessionState::new(agent.actor_id());
    session.record_claim(&id, c.ticket.rev.as_deref().unwrap(), 1800);
    let ask = agent
        .ask_human(&AskRequest {
            question: "Ship it?".into(),
            ..Default::default()
        })
        .unwrap();
    session.record_ask(&ask.ask.id);
    assert!(agent.collect_notices(&mut session).unwrap().is_empty());

    alice
        .update(&UpdateRequest {
            id: id.clone(),
            status: Some("blocked".into()),
            ..Default::default()
        })
        .unwrap();
    alice
        .comment(&id, "Wait for the schema first.", None)
        .unwrap();
    alice
        .answer(&AnswerRequest {
            ask: ask.ask.short.clone(),
            text: Some("yes".into()),
            ..Default::default()
        })
        .unwrap();
    agent.refresh().unwrap();
    let n = agent.collect_notices(&mut session).unwrap();
    let changed = n.iter().find(|x| x.kind == "changed").expect("changed");
    assert_eq!(changed.actor.as_deref(), Some("laptop/alice"));
    assert_eq!(
        changed.items,
        vec![
            "status in_progress->blocked".to_string(),
            "comment \"Wait for the schema first.\"".to_string()
        ]
    );
    assert!(n.iter().any(|x| x.kind == "answered"));
    // Delivered once.
    assert!(agent.collect_notices(&mut session).unwrap().is_empty());

    // A new conflict on a touched ticket.
    session.record_write(&id);
    let (tid, cf) = field_conflict(&f, &mut agent, "Conflicted");
    session.record_write(&tid);
    // The conflict appeared during field_conflict's reads; the notice covers seq since then.
    let n = agent.collect_notices(&mut session).unwrap();
    let conflict = n
        .iter()
        .find(|x| x.kind == "conflict")
        .unwrap_or_else(|| panic!("no conflict notice: {n:?}"));
    assert_eq!(conflict.subject.as_deref(), Some(cf.as_str()));
    assert_eq!(
        conflict.conflict.as_ref().unwrap().field.as_deref(),
        Some("priority")
    );

    // A lease that runs out with no successor.
    f.clock.advance(31 * 60 * 1000);
    let n = agent.collect_notices(&mut session).unwrap();
    assert!(n.iter().any(|x| x.kind == "lease_expired"), "{n:?}");
}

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

#[test]
fn description_merges_and_desc_conflicts_resolve_to_a_version() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let c = e
        .create(&CreateRequest {
            title: "Doc".into(),
            description: Some("one\ntwo\nthree\n".into()),
            ..Default::default()
        })
        .unwrap();
    let id = c.ticket.id.clone();
    let base = e.ticket(&id).unwrap().desc_head.unwrap();
    let created = hlc_of(c.ticket.rev.as_deref().unwrap());
    let me = e.replica_id().unwrap().clone();
    // Ours changes line two; theirs (concurrently, from the same base) changes line two too.
    let ours = e
        .update(&UpdateRequest {
            id: id.clone(),
            description: Some(DescriptionEdit::Replace {
                text: "one\nTWO (ours)\nthree\n".into(),
                base: None,
            }),
            ..Default::default()
        })
        .unwrap();
    let our_hlc = hlc_of(ours.write.rev.as_deref().unwrap());
    drop_change(
        &f,
        Hlc::new(our_hlc.wall_ms + 5, 0),
        BTreeMap::from([(me, created)]),
        vec![Op::Desc {
            ticket: TicketId::parse(&id).unwrap(),
            base: Some(matyan_core::ChangeId::parse(&base).unwrap()),
            text: "one\nTWO (theirs)\nthree\n".into(),
        }],
    );
    let t = e.ticket(&id).unwrap();
    assert_eq!(t.description, "one\nTWO (theirs)\nthree\n");
    let cf = t
        .conflicts
        .iter()
        .find(|c| c.kind == "desc")
        .expect("desc conflict")
        .clone();
    assert!(t.notes.iter().any(|n| n.kind == "revision"));
    let r = resolve(&mut e, &id, &cf.id, Choice::Ours, None);
    assert_eq!(r.write.resolved[0].choice, "ours");
    assert_eq!(
        e.ticket(&id).unwrap().description,
        "one\nTWO (ours)\nthree\n"
    );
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

#[test]
fn a_choice_per_conflict_a_comment_and_a_forced_release_are_one_change() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let (id, prio, desc) = two_conflicts(&f, &mut e);
    // An agent holds the ticket; the human force-releases it in the same change.
    let mut agent = f.agent("claude-code", "s1");
    agent
        .claim(&ClaimRequest {
            id: id.clone(),
            no_start: true,
            ..Default::default()
        })
        .unwrap();
    let before = f.change_files().len();
    let r = e
        .update(&UpdateRequest {
            id: id.clone(),
            labels: vec![SetEdit::Add("m1".into())],
            resolutions: vec![
                Resolve::pick(prio.clone(), "a"),
                Resolve::new(desc.clone(), Choice::Keep),
            ],
            comment: Some("Ours on the priority; the merged text stays.".into()),
            release_force: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(f.change_files().len(), before + 1, "one change file");
    let w = &r.write;
    assert_eq!(
        w.items,
        [
            "labels +m1".to_string(),
            "comment \"Ours on the priority; the merged text stays.\"".to_string(),
            "released the claim of laptop/claude-code#s1".to_string(),
        ],
        "{w:?}"
    );
    let resolved: Vec<(&str, &str, &str)> = w
        .resolved
        .iter()
        .map(|x| (x.conflict.as_str(), x.choice.as_str(), x.effect.as_str()))
        .collect();
    assert_eq!(
        resolved,
        [
            (prio.as_str(), "ours", "priority 1->3"),
            (desc.as_str(), "keep", "description stays merged"),
        ]
    );
    let t = e.ticket(&id).unwrap();
    assert_eq!(t.ticket.priority, Some(3));
    assert_eq!(t.ticket.open_conflicts, 0);
    assert!(t.ticket.claim.is_none(), "{:?}", t.ticket.claim);
    assert_eq!(t.notes.last().unwrap().kind, "comment");
    // The human line shows the value now, not the candidate the fold kept.
    let c = e.conflict(&prio).unwrap();
    assert_eq!(c.now, Some(json!(3)));
    assert!(
        c.human_line()
            .ends_with("now 3  (resolved by laptop/alice, ours)"),
        "{}",
        c.human_line()
    );
    // Resolving the same conflict twice in one update is refused; the old form still works.
    let err = e
        .update(&UpdateRequest {
            id: id.clone(),
            resolve: vec![prio.clone()],
            resolutions: vec![Resolve::new(prio.clone(), Choice::Keep)],
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Arg, "{err:?}");
}

#[test]
fn get_of_a_description_conflict_shows_the_overlapping_hunk() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let (id, _, desc) = two_conflicts(&f, &mut e);
    let GetResult::Conflict(c) = e.get(&desc).unwrap() else {
        panic!("not a conflict");
    };
    let d = c.detail.as_ref().expect("get fills the detail");
    assert_eq!(d.hunks.len(), 1, "{d:?}");
    let h = &d.hunks[0];
    assert_eq!(h.line, 2);
    assert_eq!(h.base, ["- [ ] skew warning in doctor and status"]);
    assert_eq!(
        h.sides,
        [
            vec!["- [x] skew warning in doctor and status".to_string()],
            vec!["- [ ] skew warning in doctor only".to_string()],
        ]
    );
    let note = d.revision_note.clone().expect("the revision note");
    assert!(e.ticket(&id).unwrap().notes.iter().any(|n| n.id == note));
    let v = compact::View::new(e.actor_id(), e.now_ms());
    let text = compact::conflict_detail(&v, &c, false);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[1], "overlap 1 of 1, near line 2:");
    assert_eq!(lines[2], "  base| - [ ] skew warning in doctor and status");
    assert_eq!(lines[3], "  a   | - [x] skew warning in doctor and status");
    assert_eq!(lines[4], "  b   | - [ ] skew warning in doctor only");
    assert_eq!(
        lines[5],
        format!("the description now holds b's hunk; a's full text is note {note}")
    );
    assert_eq!(lines[6], "choices: keep | ours (a) | theirs (b) | edit");
    // Full detail adds both versions.
    let full = compact::conflict_detail(&v.clone().full(true), &c, false);
    assert!(
        full.contains(
            "--- version a\nIntro\n- [x] skew warning in doctor and status\nEnd\n--- version b\n"
        ),
        "{full}"
    );
}
