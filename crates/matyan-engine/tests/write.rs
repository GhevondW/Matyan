//! The write path and the operations: round trips, every op type in the files, guards,
//! `human_only`, claims and leases across actors.

mod common;

use common::Fixture;
use matyan_engine::*;
use serde_json::{Value, json};

fn create(e: &mut Engine, title: &str) -> String {
    e.create(&CreateRequest {
        title: title.into(),
        ..Default::default()
    })
    .unwrap()
    .ticket
    .id
}

/// The ops of the newest change file.
fn last_ops(f: &Fixture) -> Vec<Value> {
    let mut files = f.change_files();
    files.sort_by_key(|(_, v)| {
        let h: matyan_core::Hlc = v["hlc"].as_str().unwrap().parse().unwrap();
        h
    });
    files.last().unwrap().1["ops"].as_array().unwrap().clone()
}

#[test]
fn create_update_list_show_round_trip() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let dep = create(&mut e, "Dependency");
    let r = e
        .create(&CreateRequest {
            title: "Round trip".into(),
            description: Some("Line one\n".into()),
            ticket_type: Some("bug".into()),
            priority: Some(1),
            labels: vec!["core".into(), "m1".into()],
            deps: vec![dep.clone()],
            links: vec!["related:mt-zzzz".into()],
            discovered_from: Some(dep.clone()),
            assignee: Some("bob".into()),
            ..Default::default()
        })
        .unwrap();
    let id = r.ticket.id.clone();
    assert_eq!(r.ticket.priority, Some(1));
    assert_eq!(r.ticket.ticket_type.as_deref(), Some("bug"));
    assert_eq!(r.ticket.waiting_on, vec![dep.clone()]);
    assert_eq!(
        r.ticket.links,
        vec![format!("discovered_from:{dep}"), "related:mt-zzzz".into()]
    );
    let ops = last_ops(&f);
    let types: Vec<&str> = ops.iter().map(|o| o["t"].as_str().unwrap()).collect();
    assert_eq!(
        types,
        vec![
            "create", "set", "set", "set", "set", "set", "add", "add", "add", "add", "add", "desc"
        ]
    );
    assert_eq!(
        ops[1],
        json!({"t":"set","ticket":id,"field":"title","value":"Round trip"})
    );
    assert_eq!(ops[11]["base"], Value::Null);

    let u = e
        .update(&UpdateRequest {
            id: id.clone(),
            title: Some("Round trip, renamed".into()),
            status: Some("in_progress".into()),
            priority: Some(1), // unchanged
            assignee: Some(None),
            labels: vec![SetEdit::Add("ux".into()), SetEdit::Remove("m1".into())],
            deps: vec![SetEdit::Remove(dep.clone())],
            fields: [("estimate".to_string(), json!(3))].into_iter().collect(),
            description: Some(DescriptionEdit::Append("Line two".into())),
            ..Default::default()
        })
        .unwrap();
    assert!(u.write.change.is_some());
    assert!(u.write.unchanged.contains(&"priority".to_string()));
    let deps_item = format!("deps -{dep}");
    assert_eq!(
        u.write.items,
        vec![
            "title",
            "status todo->in_progress",
            "assignee bob->null",
            "estimate null->3",
            "labels +ux -m1",
            deps_item.as_str(),
            "description appended",
        ]
    );
    let t = e.ticket(&id).unwrap();
    assert_eq!(t.ticket.title, "Round trip, renamed");
    assert_eq!(t.ticket.labels, vec!["core", "ux"]);
    assert!(t.ticket.deps.is_empty());
    assert_eq!(t.ticket.assignee, None);
    assert_eq!(t.ticket.fields["estimate"], json!(3));
    assert_eq!(t.description, "Line one\n\nLine two");
    assert_eq!(t.ticket.rev, u.write.rev);

    // Short forms of the ID.
    let suffix = id.split_once('-').unwrap().1.to_string();
    assert_eq!(e.resolve_ticket(&suffix).unwrap().to_string(), id);
    assert_eq!(e.resolve_ticket(&id[..6]).unwrap().to_string(), id);
    let err = e.resolve_ticket("mt-zzzzz").unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);

    // Listing and the JSON shape of cli.md 5.2.
    let l = e.list(&ListFilter::default()).unwrap();
    assert_eq!(l.total, 2);
    let j = serde_json::to_value(&l.tickets[0]).unwrap();
    for key in [
        "id",
        "title",
        "status",
        "category",
        "priority",
        "type",
        "assignee",
        "labels",
        "deps",
        "waiting_on",
        "links",
        "fields",
        "sets",
        "deleted",
        "claim",
        "open_conflicts",
        "open_asks",
        "rev",
        "created",
        "updated",
    ] {
        assert!(j.get(key).is_some(), "missing key {key}");
    }

    // Done tickets are hidden by default.
    e.update(&UpdateRequest {
        id: dep.clone(),
        status: Some("done".into()),
        ..Default::default()
    })
    .unwrap();
    let l = e.list(&ListFilter::default()).unwrap();
    assert_eq!(l.total, 1);
    assert_eq!(l.hidden.done, 1);
    let l = e
        .list(&ListFilter {
            all: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(l.total, 2);
}

#[test]
fn every_op_type_is_written_as_specified() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(&mut e, "Ops");

    e.comment(&id, "A comment", None).unwrap();
    assert_eq!(
        last_ops(&f),
        vec![json!({"t":"note","ticket":id,"kind":"comment","body":"A comment"})]
    );
    e.comment(&id, "Log", Some("worklog")).unwrap();
    assert_eq!(last_ops(&f)[0]["kind"], "worklog");
    assert_eq!(
        e.comment(&id, "x", Some("handoff")).unwrap_err().code,
        ErrorCode::Arg
    );
    assert_eq!(
        e.comment(&id, "x", Some("revision")).unwrap_err().code,
        ErrorCode::Arg
    );

    let c = e
        .claim(&ClaimRequest {
            id: id.clone(),
            lease_s: Some(600),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(c.claim, ClaimKind::Claimed);
    assert_eq!(
        last_ops(&f),
        vec![
            json!({"t":"set","ticket":id,"field":"status","value":"in_progress"}),
            json!({"t":"claim","ticket":id,"lease_s":600}),
        ]
    );

    let h = e
        .handoff(&HandoffRequest {
            id: id.clone(),
            body: "Done: a\nNext: b".into(),
            release: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(h.released.as_ref().unwrap().to.as_deref(), Some("todo"));
    assert_eq!(
        last_ops(&f),
        vec![
            json!({"t":"note","ticket":id,"kind":"handoff","body":"Done: a\nNext: b"}),
            json!({"t":"set","ticket":id,"field":"status","value":"todo"}),
            json!({"t":"release","ticket":id}),
        ]
    );

    let a = e
        .ask_human(&AskRequest {
            question: "Left or right?".into(),
            options: vec!["left".into(), "right".into()],
            ticket: Some(id.clone()),
            block: true,
        })
        .unwrap();
    assert_eq!(
        last_ops(&f),
        vec![
            json!({"t":"ask","question":"Left or right?","options":["left","right"],"ticket":id}),
            json!({"t":"set","ticket":id,"field":"status","value":"blocked"}),
        ]
    );
    assert!(a.ask.short.starts_with("q-") && a.ask.short.len() == 10);

    let ans = e
        .answer(&AnswerRequest {
            ask: a.ask.short.clone(),
            option: Some(2),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(ans.ask.answer.as_ref().unwrap().text, "right");
    assert_eq!(
        last_ops(&f),
        vec![json!({"t":"answer","ask":a.ask.id,"text":"right"})]
    );

    e.config_set("lease_s", json!(900)).unwrap();
    assert_eq!(
        last_ops(&f),
        vec![json!({"t":"config","key":"lease_s","value":900})]
    );
    assert_eq!(e.config_get("lease_s").unwrap().value, json!(900));
    assert_eq!(
        e.config_set("lease_s", json!(5)).unwrap_err().code,
        ErrorCode::Arg
    );
    // Same value again writes nothing.
    assert!(
        e.config_set("lease_s", json!(900))
            .unwrap()
            .write
            .change
            .is_none()
    );

    e.update(&UpdateRequest {
        id: id.clone(),
        deleted: Some(true),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        last_ops(&f),
        vec![json!({"t":"set","ticket":id,"field":"deleted","value":true})]
    );
    let err = e
        .update(&UpdateRequest {
            id: id.clone(),
            title: Some("x".into()),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Deleted);
    e.update(&UpdateRequest {
        id: id.clone(),
        deleted: Some(false),
        ..Default::default()
    })
    .unwrap();

    // Description edits must match exactly once.
    e.update(&UpdateRequest {
        id: id.clone(),
        description: Some(DescriptionEdit::Replace {
            text: "a b a".into(),
            base: None,
        }),
        ..Default::default()
    })
    .unwrap();
    let err = e
        .update(&UpdateRequest {
            id: id.clone(),
            description: Some(DescriptionEdit::Edits(vec![TextEdit {
                old: "a".into(),
                new: "c".into(),
            }])),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NoMatch);
    e.update(&UpdateRequest {
        id: id.clone(),
        description: Some(DescriptionEdit::Edits(vec![TextEdit {
            old: "b".into(),
            new: "B".into(),
        }])),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(e.ticket(&id).unwrap().description, "a B a");
    let ops = last_ops(&f);
    assert_eq!(ops[0]["t"], "desc");
    assert!(ops[0]["base"].is_string());

    // Every file is valid, and every HLC is unique and increasing per replica.
    let files = f.change_files();
    let mut hlcs: Vec<matyan_core::Hlc> = files
        .iter()
        .map(|(_, v)| v["hlc"].as_str().unwrap().parse().unwrap())
        .collect();
    let n = hlcs.len();
    hlcs.sort();
    hlcs.dedup();
    assert_eq!(hlcs.len(), n);
    for (_, v) in &files {
        assert!(
            v["seen"].as_object().unwrap().is_empty(),
            "one replica sees nobody"
        );
    }
}

#[test]
fn hlcs_increase_when_the_clock_goes_backwards() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(&mut e, "Clock");
    for i in 0..50 {
        if i % 10 == 0 {
            f.clock.rewind(60_000);
        }
        e.comment(&id, &format!("n{i}"), None).unwrap();
    }
    let mut hlcs: Vec<matyan_core::Hlc> = f
        .change_files()
        .iter()
        .map(|(_, v)| v["hlc"].as_str().unwrap().parse().unwrap())
        .collect();
    let n = hlcs.len();
    hlcs.sort();
    hlcs.dedup();
    assert_eq!(hlcs.len(), n, "all HLCs distinct");
    assert_eq!(e.ticket(&id).unwrap().notes.len(), 50);
}

#[test]
fn stale_guards() {
    let f = Fixture::dir_mode();
    let mut alice = f.human();
    let mut agent = f.agent("claude-code", "s1");
    let id = create(&mut alice, "Guarded");
    let rev = agent.ticket(&id).unwrap().ticket.rev.unwrap();

    // The agent's own writes never make its guard fail.
    agent.comment(&id, "mine", None).unwrap();
    agent
        .update(&UpdateRequest {
            id: id.clone(),
            priority: Some(0),
            guards: Guards {
                if_rev: Some(rev.clone()),
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap();

    // Another actor's write does.
    alice
        .update(&UpdateRequest {
            id: id.clone(),
            status: Some("blocked".into()),
            ..Default::default()
        })
        .unwrap();
    let err = agent
        .update(&UpdateRequest {
            id: id.clone(),
            status: Some("review".into()),
            guards: Guards {
                if_rev: Some(rev.clone()),
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Stale);
    assert!(err.message.contains("laptop/alice"), "{}", err.message);
    assert!(
        err.message.contains("status todo->blocked"),
        "{}",
        err.message
    );
    let cur = err.current.expect("E_STALE carries the ticket");
    assert_eq!(cur.ticket.status.as_deref(), Some("blocked"));

    let err = agent
        .claim(&ClaimRequest {
            id: id.clone(),
            guards: Guards {
                if_status: Some("todo".into()),
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Stale);
    // A rev no change has fails too; a malformed one is E_ARG.
    let bad = agent
        .update(&UpdateRequest {
            id: id.clone(),
            priority: Some(3),
            guards: Guards {
                if_rev: Some("2020-01-01T00:00:00.000Z/0".into()),
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(bad.code, ErrorCode::Stale);
    let bad = agent
        .update(&UpdateRequest {
            id: id.clone(),
            priority: Some(3),
            guards: Guards {
                if_rev: Some("yesterday".into()),
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(bad.code, ErrorCode::Arg);
    // With the current rev it works.
    let now = agent.ticket(&id).unwrap().ticket.rev;
    agent
        .update(&UpdateRequest {
            id: id.clone(),
            status: Some("review".into()),
            guards: Guards {
                if_rev: now,
                if_status: Some("blocked".into()),
            },
            ..Default::default()
        })
        .unwrap();
}

#[test]
fn human_only_and_unknown_statuses() {
    let f = Fixture::dir_mode();
    let mut alice = f.human();
    alice.config_set("human_only", json!(["done"])).unwrap();
    let id = create(&mut alice, "Human only");
    let mut agent = f.agent("claude-code", "s1");
    let err = agent
        .update(&UpdateRequest {
            id: id.clone(),
            status: Some("done".into()),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::HumanOnly);
    let err = agent
        .update(&UpdateRequest {
            id: id.clone(),
            status: Some("shipped".into()),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::UnknownStatus);
    assert!(err.message.contains("in_progress"));
    let err = agent
        .create(&CreateRequest {
            title: "x".into(),
            status: Some("done".into()),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::HumanOnly);
    // Agents can't change well-known settings.
    assert_eq!(
        agent.config_set("lease_s", json!(600)).unwrap_err().code,
        ErrorCode::HumanOnly
    );
    // Other keys are fine.
    agent.config_set("team.channel", json!("#dev")).unwrap();
    // The human can; leaving a human-only status is allowed for an agent.
    alice
        .update(&UpdateRequest {
            id: id.clone(),
            status: Some("done".into()),
            ..Default::default()
        })
        .unwrap();
    agent
        .update(&UpdateRequest {
            id: id.clone(),
            status: Some("todo".into()),
            ..Default::default()
        })
        .unwrap();
}

#[test]
fn claims_across_actors_and_leases() {
    let f = Fixture::dir_mode();
    let mut alice = f.human();
    let id = create(&mut alice, "Claimable");
    let mut a1 = f.agent("claude-code", "s1");
    let mut a2 = f.agent("claude-code", "s2");
    let mut codex = f.agent("codex", "x1");

    let c = a1
        .claim(&ClaimRequest {
            id: id.clone(),
            lease_s: Some(600),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(c.status.unwrap().to.as_deref(), Some("in_progress"));
    assert!(!c.local_until_sync);

    // Someone else: refused; another session of the same agent: refused without takeover.
    let err = codex
        .claim(&ClaimRequest {
            id: id.clone(),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Claimed);
    assert!(
        err.message.contains("laptop/claude-code#s1"),
        "{}",
        err.message
    );
    assert_eq!(
        codex
            .claim(&ClaimRequest {
                id: id.clone(),
                takeover: true,
                ..Default::default()
            })
            .unwrap_err()
            .code,
        ErrorCode::Claimed
    );
    assert_eq!(
        a2.claim(&ClaimRequest {
            id: id.clone(),
            ..Default::default()
        })
        .unwrap_err()
        .code,
        ErrorCode::Claimed
    );
    // Renewal by the holder.
    assert_eq!(
        a1.claim(&ClaimRequest {
            id: id.clone(),
            ..Default::default()
        })
        .unwrap()
        .claim,
        ClaimKind::Renewed
    );
    // Release by a non-holder fails; the other session may force it.
    assert_eq!(
        codex
            .release(&ReleaseRequest {
                id: id.clone(),
                force: true,
                ..Default::default()
            })
            .unwrap_err()
            .code,
        ErrorCode::NotHolder
    );
    // Takeover by another session of the same agent.
    let t = a2
        .claim(&ClaimRequest {
            id: id.clone(),
            takeover: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        t.claim,
        ClaimKind::TookOver {
            from: "laptop/claude-code#s1".into()
        }
    );
    assert_eq!(
        a2.ticket(&id).unwrap().ticket.claim.unwrap().actor,
        "laptop/claude-code#s2"
    );

    // Ready work excludes it for others and keeps it for the holder.
    assert_eq!(codex.next(&NextQuery::default()).unwrap().ready, 0);
    let n = a2.next(&NextQuery::default()).unwrap();
    assert_eq!(n.holding, vec![id.clone()]);

    // The lease runs out: anyone may claim, and an active ticket without a valid claim is stale.
    f.clock.advance(31 * 60 * 1000);
    let n = codex.next(&NextQuery::default()).unwrap();
    assert_eq!(n.stale.len(), 1, "{n:?}");
    let c = codex
        .claim(&ClaimRequest {
            id: id.clone(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(c.claim, ClaimKind::Claimed);
    assert_eq!(
        codex.ticket(&id).unwrap().ticket.claim.unwrap().actor,
        "laptop/codex#x1"
    );
    // The human may take over any claim.
    let t = alice
        .claim(&ClaimRequest {
            id: id.clone(),
            takeover: true,
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(t.claim, ClaimKind::TookOver { .. }));
    // Release rule: in_progress goes back to todo.
    let r = alice
        .release(&ReleaseRequest {
            id: id.clone(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.status.to.as_deref(), Some("todo"));
    assert_eq!(
        alice
            .release(&ReleaseRequest {
                id: id.clone(),
                ..Default::default()
            })
            .unwrap_err()
            .code,
        ErrorCode::NotHolder
    );
}

#[test]
fn next_with_claim_takes_the_best_ticket() {
    let f = Fixture::dir_mode();
    let mut alice = f.human();
    let low = alice
        .create(&CreateRequest {
            title: "Low".into(),
            priority: Some(3),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    let high = alice
        .create(&CreateRequest {
            title: "High".into(),
            priority: Some(0),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    let blocked = alice
        .create(&CreateRequest {
            title: "Waits".into(),
            priority: Some(0),
            deps: vec![low.clone()],
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    let mut agent = f.agent("claude-code", "s1");
    let n = agent.next(&NextQuery::default()).unwrap();
    let ids: Vec<&str> = n.tickets.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec![high.as_str(), low.as_str()]);
    let r = agent.next_claim(&NextClaimRequest::default()).unwrap();
    assert_eq!(r.ticket.unwrap().ticket.id, high);
    assert_eq!(r.ready, 1);
    let mut other = f.agent("codex", "x");
    let r = other.next_claim(&NextClaimRequest::default()).unwrap();
    assert_eq!(r.ticket.unwrap().ticket.id, low);
    let r = other.next(&NextQuery::default()).unwrap();
    assert_eq!(r.ready, 0);
    let why = r.why_none.unwrap();
    assert!(why.starts_with("ready 0 (todo"), "{why}");
    assert!(why.contains("wait on deps"), "{why}");
    let _ = blocked;
}

#[test]
fn cycles_are_refused_and_derived() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let a = create(&mut e, "A");
    let b = e
        .create(&CreateRequest {
            title: "B".into(),
            deps: vec![a.clone()],
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    let err = e
        .update(&UpdateRequest {
            id: a.clone(),
            deps: vec![SetEdit::Add(b.clone())],
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Cycle);
    let err = e
        .update(&UpdateRequest {
            id: a.clone(),
            deps: vec![SetEdit::Add(a.clone())],
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Cycle);
    assert!(e.conflicts(&ConflictFilter::default()).unwrap().is_empty());
}

#[test]
fn ticket_id_collisions_draw_again() {
    let f = Fixture::dir_mode();
    // A random source that repeats the same bytes twice, then counts up.
    let counter = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
    let c2 = counter.clone();
    let mut opts = f.options(None);
    opts.random = Some(matyan_engine::open::random_from(move |buf: &mut [u8]| {
        let n = c2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let v = if n < 3 { 7 } else { n };
        for b in buf.iter_mut() {
            *b = v;
        }
    }));
    let mut e = Engine::open(opts).unwrap();
    let a = create(&mut e, "One");
    let b = create(&mut e, "Two");
    assert_ne!(a, b);
    assert!(counter.load(std::sync::atomic::Ordering::SeqCst) >= 3);
}

#[test]
fn an_untrusted_project_reads_but_does_not_write() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(&mut e, "Trusted write");
    e.config_set("context", json!("Run the tests.")).unwrap();
    assert!(e.revoke_trust().unwrap());
    let mut e = f.human();
    assert!(!e.is_trusted());
    assert_eq!(e.ticket(&id).unwrap().ticket.title, "Trusted write");
    let err = e.comment(&id, "nope", None).unwrap_err();
    assert_eq!(err.code, ErrorCode::Untrusted);
    assert_eq!(e.project_context().unwrap(), None);
    assert_eq!(e.resume(&ResumeQuery::default()).unwrap().context, None);
    e.trust().unwrap();
    assert_eq!(
        e.project_context().unwrap().as_deref(),
        Some("Run the tests.")
    );
}

#[test]
fn a_failed_write_leaves_no_file_and_an_unchanged_index() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(&mut e, "Before");
    let before = f.change_files().len();
    // An invalid value is refused before anything touches the disk.
    let err = e
        .update(&UpdateRequest {
            id: id.clone(),
            title: Some("x".repeat(300)),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Arg);
    let err = e
        .update(&UpdateRequest {
            id: id.clone(),
            labels: vec![SetEdit::Add("has space".into())],
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Arg);
    assert_eq!(f.change_files().len(), before);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let ops = f.data_dir().join("ops");
        let month = std::fs::read_dir(&ops)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        std::fs::set_permissions(&month, std::fs::Permissions::from_mode(0o555)).unwrap();
        std::fs::set_permissions(&ops, std::fs::Permissions::from_mode(0o555)).unwrap();
        let r = e.comment(&id, "won't land", None);
        std::fs::set_permissions(&month, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&ops, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(r.is_err());
        assert_eq!(f.change_files().len(), before);
        assert!(e.ticket(&id).unwrap().notes.is_empty());
    }
}
