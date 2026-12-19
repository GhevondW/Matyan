//! The conflict review (every choice), the inbox (answers, approve, return, bulk choices) and
//! sync, driven with synthetic keys against the fake backend.

mod common;

use common::*;
use matyan_tui::fake::{FakeBackend, Write};
use matyan_tui::model::{ClaimInfo, ConflictInfo, ConflictKind, SyncReport, SyncStatus};
use matyan_tui::{App, ResolveChoice, ScreenKind, TicketUpdate, UiError, render_ascii};
use ratatui::crossterm::event::KeyCode;
use serde_json::json;

fn last_update(app: &App<FakeBackend>) -> TicketUpdate {
    app.backend()
        .updates()
        .last()
        .cloned()
        .cloned()
        .expect("an update")
}

fn choices(u: &TicketUpdate) -> Vec<(String, ResolveChoice)> {
    u.resolutions
        .iter()
        .map(|r| (r.conflict.clone(), r.choice))
        .collect()
}

/// `!` opens mt-9a1cd: row 0 is the status conflict, row 1 the description conflict.
fn review() -> App<FakeBackend> {
    let mut app = app(project());
    press(&mut app, "!");
    assert_eq!(app.current_ticket(), Some("mt-9a1cd"));
    app
}

#[test]
fn take_ours_and_keep_save_one_update_then_move_on() {
    let mut app = review();
    press(&mut app, "ojmw");
    enter(&mut app);
    let u = last_update(&app);
    assert_eq!(u.id, "mt-9a1cd");
    assert_eq!(
        choices(&u),
        vec![
            ("cf-0d4e7a11b9c3".into(), ResolveChoice::Pick('a')),
            ("cf-81d0c4a9e2b7".into(), ResolveChoice::Keep),
        ]
    );
    // The value of ours is written.
    assert_eq!(summary_of(app.backend(), "mt-9a1cd").status, "in_progress");
    // The screen moves to the next ticket with conflicts.
    assert_eq!(app.screen(), ScreenKind::Review);
    assert_eq!(app.current_ticket(), Some("mt-k3m9x"));
}

#[test]
fn take_theirs_and_a_candidate_by_number() {
    let mut app = review();
    press(&mut app, "t");
    press(&mut app, "j2");
    press(&mut app, "w");
    enter(&mut app);
    let u = last_update(&app);
    assert_eq!(
        choices(&u),
        vec![
            ("cf-0d4e7a11b9c3".into(), ResolveChoice::Pick('b')),
            ("cf-81d0c4a9e2b7".into(), ResolveChoice::Pick('b')),
        ]
    );
    // A number past the candidates is refused.
    press(&mut app, "9");
    assert_eq!(app.toast_text(), Some("there are only 2 candidates"));
}

#[test]
fn edit_a_field_value() {
    let mut app = review();
    press(&mut app, "e");
    assert_eq!(app.overlay_name(), Some("prompt"));
    let text = render_ascii(&app, 80, 24).join("\n");
    assert!(text.contains("> review"), "{text}");
    app.handle_key(ctrl('u'));
    press(&mut app, "nope");
    enter(&mut app);
    assert!(app.toast_text().unwrap().starts_with("unknown status nope"));
    press(&mut app, "e");
    app.handle_key(ctrl('u'));
    press(&mut app, "blocked");
    enter(&mut app);
    press(&mut app, "w");
    let text = render_ascii(&app, 80, 24).join("\n");
    assert!(text.contains("set status = \"blocked\""), "{text}");
    assert!(text.contains("resolve cf-0d4e7a11b9c3 (edit)"), "{text}");
    enter(&mut app);
    let u = last_update(&app);
    assert_eq!(u.status.as_deref(), Some("blocked"));
    assert_eq!(
        choices(&u),
        vec![("cf-0d4e7a11b9c3".into(), ResolveChoice::Edit)]
    );
}

#[test]
fn edit_the_description_with_markers() {
    let mut app = review();
    press(&mut app, "je");
    let req = app.take_editor_request().expect("the editor opens");
    assert_eq!(
        req.text,
        "Generate HLCs as in format.md section 5, under the write lock.\n\
         - [ ] generation under the lock\n\
         <<<<<<< a laptop/claude-code#k3m9x2tw (ours)\n\
         - [x] skew warning in doctor and status\n\
         ||||||| base\n\
         - [ ] skew warning in doctor and status\n\
         =======\n\
         - [ ] skew warning in doctor only\n\
         >>>>>>> b desk/ghevond (theirs)\n"
    );
    // Markers left in: not accepted, and the draft is kept.
    app.finish_editor(Ok(req.text.clone()));
    assert_eq!(
        app.toast_text(),
        Some("the text still has conflict markers; e edits it again")
    );
    press(&mut app, "w");
    assert_eq!(
        app.toast_text(),
        Some("nothing staged: choose with o, t, 1-9, m, e or D first")
    );
    press(&mut app, "e");
    let again = app.take_editor_request().unwrap();
    assert_eq!(again.text, req.text);
    let fixed = "Generate HLCs as in format.md section 5, under the write lock.\n\
                 - [ ] generation under the lock\n\
                 - [x] skew warning in doctor only\n";
    app.finish_editor(Ok(fixed.into()));
    press(&mut app, "w");
    enter(&mut app);
    let u = last_update(&app);
    let d = u.description.clone().unwrap();
    assert_eq!(d.text, fixed);
    // The base is the head the review showed.
    assert_eq!(d.base.as_deref(), Some("5863fa6b85651ef0daf64a4be6c1df6e"));
    assert_eq!(
        choices(&u),
        vec![("cf-81d0c4a9e2b7".into(), ResolveChoice::Edit)]
    );
}

#[test]
fn delete_the_ticket_resolves_every_row() {
    let mut app = review();
    press(&mut app, "D");
    let got = render_ascii(&app, 77, 12);
    assert!(
        got[3].contains("delete") && got[4].contains("delete"),
        "{got:?}"
    );
    press(&mut app, "w");
    let text = render_ascii(&app, 80, 24).join("\n");
    assert!(text.contains("set deleted = true"), "{text}");
    enter(&mut app);
    let u = last_update(&app);
    assert_eq!(u.deleted, Some(true));
    assert_eq!(
        choices(&u),
        vec![
            ("cf-0d4e7a11b9c3".into(), ResolveChoice::Edit),
            ("cf-81d0c4a9e2b7".into(), ResolveChoice::Edit),
        ]
    );
}

#[test]
fn keep_all_and_undo() {
    let mut app = review();
    press(&mut app, "M");
    let got = render_ascii(&app, 77, 12);
    assert!(
        got[10].contains("2 choices staged, not saved"),
        "{}",
        got[10]
    );
    press(&mut app, "u");
    let got = render_ascii(&app, 77, 12);
    assert!(got[10].contains("1 choice staged"), "{}", got[10]);
    press(&mut app, "w");
    enter(&mut app);
    assert_eq!(
        choices(&last_update(&app)),
        vec![("cf-81d0c4a9e2b7".into(), ResolveChoice::Keep)]
    );
}

#[test]
fn leaving_with_staged_choices_asks_first() {
    let mut app = review();
    press(&mut app, "o");
    esc(&mut app);
    assert_eq!(app.overlay_name(), Some("confirm"));
    let text = render_ascii(&app, 80, 24).join("\n");
    assert!(text.contains("discard 1 staged choice? y/N"), "{text}");
    press(&mut app, "n");
    assert_eq!(app.screen(), ScreenKind::Review);
    press(&mut app, "]");
    assert_eq!(app.overlay_name(), Some("confirm"));
    press(&mut app, "y");
    assert_eq!(app.current_ticket(), Some("mt-k3m9x"));
    assert!(app.backend().updates().is_empty());
    // Ctrl-C asks too.
    press(&mut app, "o");
    app.handle_key(ctrl('c'));
    assert_eq!(app.overlay_name(), Some("confirm"));
    assert!(!app.should_quit());
    press(&mut app, "y");
    assert!(app.should_quit());
}

#[test]
fn a_refresh_that_resolves_a_staged_row_clears_its_choice() {
    let mut app = review();
    press(&mut app, "o");
    {
        let b = app.backend_mut();
        let t = b.ticket_mut("mt-9a1cd").unwrap();
        t.conflicts.retain(|c| c.id != "cf-0d4e7a11b9c3");
        b.dirty = true;
    }
    app.tick(now() + 2_000);
    assert!(
        app.toasts().contains(
            &"cf-0d4e7a11b9c3 was resolved elsewhere; its choice was cleared".to_string()
        ),
        "{:?}",
        app.toasts()
    );
    // A conflict that changed under its choice is marked `changed`.
    press(&mut app, "m");
    {
        let b = app.backend_mut();
        let t = b.ticket_mut("mt-9a1cd").unwrap();
        t.conflicts[0].desc.as_mut().unwrap().now = "something else\n".into();
        b.dirty = true;
    }
    app.tick(now() + 4_100);
    let got = render_ascii(&app, 77, 12);
    assert!(got[3].contains("changed"), "{got:?}");
}

fn claim_conflict() -> ConflictInfo {
    let mut a = candidate("laptop/claude-code#aaaa1111", true, hlc(12, 20, 9, 0));
    a.summary = "claim".into();
    let mut b = candidate("desk/claude-code#bbbb2222", false, hlc(12, 20, 9, 1));
    b.summary = "claim".into();
    ConflictInfo {
        id: "cf-c1a1c1a1c1a1".into(),
        kind: ConflictKind::Claim,
        ticket: "mt-v7c2d".into(),
        candidates: vec![a, b],
        result: Some(0),
        ..ConflictInfo::default()
    }
}

#[test]
fn claim_conflicts_dismiss_or_force_release() {
    let mut b = project();
    let t = b.ticket_mut("mt-v7c2d").unwrap();
    t.conflicts = vec![claim_conflict()];
    t.claim = Some(ClaimInfo {
        holder: "laptop/claude-code#aaaa1111".into(),
        lease_ends_ms: now() + 600_000,
    });
    let mut app = app(b);
    // Claims are not in the inbox, but they are in the review, after the inbox's tickets.
    press(&mut app, "!]]");
    assert_eq!(app.current_ticket(), Some("mt-v7c2d"));
    let got = render_ascii(&app, 77, 12);
    assert!(
        got[11].starts_with(" m dismiss  f force-release"),
        "{}",
        got[11]
    );
    press(&mut app, "o");
    assert!(
        app.toast_text()
            .unwrap()
            .starts_with("a claim can't be written")
    );
    press(&mut app, "e");
    assert!(
        app.toast_text()
            .unwrap()
            .starts_with("a claim can't be edited")
    );
    press(&mut app, "mw");
    enter(&mut app);
    assert_eq!(
        choices(&last_update(&app)),
        vec![("cf-c1a1c1a1c1a1".into(), ResolveChoice::Dismiss)]
    );
    // Force-release.
    let t = app.backend_mut().ticket_mut("mt-v7c2d").unwrap();
    t.conflicts = vec![claim_conflict()];
    app.backend_mut().dirty = true;
    app.tick(now() + 2_000);
    press(&mut app, "!]]");
    press(&mut app, "fw");
    let text = render_ascii(&app, 80, 24).join("\n");
    assert!(text.contains("release (force)"), "{text}");
    enter(&mut app);
    let u = last_update(&app);
    assert!(u.release_force);
    assert_eq!(
        choices(&u),
        vec![("cf-c1a1c1a1c1a1".into(), ResolveChoice::Keep)]
    );
}

#[test]
fn cycle_conflicts_remove_a_dependency() {
    let mut b = project();
    let cycle = ConflictInfo {
        id: "cf-90b025a1ac45".into(),
        kind: ConflictKind::Cycle,
        ticket: "mt-v7c2d".into(),
        cycle: vec![
            ("mt-v7c2d".into(), "mt-q8w3e".into()),
            ("mt-q8w3e".into(), "mt-v7c2d".into()),
        ],
        ..ConflictInfo::default()
    };
    b.ticket_mut("mt-v7c2d").unwrap().conflicts = vec![cycle];
    let mut app = app(b);
    press(&mut app, "!]]");
    assert_eq!(app.current_ticket(), Some("mt-v7c2d"));
    let got = render_ascii(&app, 77, 12).join("\n");
    assert!(got.contains("mt-v7c2d -> mt-q8w3e -> mt-v7c2d"), "{got}");
    press(&mut app, "m");
    assert!(
        app.toast_text()
            .unwrap()
            .starts_with("a cycle can't be kept")
    );
    press(&mut app, "x");
    assert_eq!(app.overlay_name(), Some("cycle"));
    press(&mut app, "j");
    enter(&mut app);
    let u = last_update(&app);
    assert_eq!(u.id, "mt-q8w3e");
    assert_eq!(u.deps, vec!["-mt-v7c2d"]);
    assert!(u.resolutions.is_empty());
}

#[test]
fn create_and_delete_conflicts() {
    let mut b = project();
    let mut d = candidate(DESK, false, hlc(12, 20, 8, 30));
    d.deletes = true;
    let mut e = candidate(LAPTOP_AGENT, true, hlc(12, 20, 8, 31));
    e.summary = "status".into();
    let del = ConflictInfo {
        id: "cf-5d1e2f3a4b5c".into(),
        kind: ConflictKind::Delete,
        ticket: "mt-v7c2d".into(),
        candidates: vec![d, e],
        result: Some(0),
        deleted_now: true,
        ..ConflictInfo::default()
    };
    let created = ConflictInfo {
        id: "cf-cccccccccccc".into(),
        kind: ConflictKind::Create,
        ticket: "mt-v7c2d".into(),
        candidates: vec![
            candidate(LAPTOP_AGENT, true, hlc(12, 20, 8, 0)),
            candidate(DESK, false, hlc(12, 20, 8, 1)),
        ],
        result: Some(0),
        ..ConflictInfo::default()
    };
    b.ticket_mut("mt-v7c2d").unwrap().conflicts = vec![del, created];
    let mut app = app(b);
    press(&mut app, "!]]");
    assert_eq!(app.current_ticket(), Some("mt-v7c2d"));
    // Delete: o restores (the edit is ours), t keeps it deleted.
    let got = render_ascii(&app, 77, 12);
    assert!(
        got[11].starts_with(" t keep deleted (theirs)  o restore (ours)"),
        "{}",
        got[11]
    );
    press(&mut app, "o");
    // Create: splitting is not in v1.
    press(&mut app, "jo");
    assert!(
        app.toast_text()
            .unwrap()
            .starts_with("splitting a collided ID")
    );
    press(&mut app, "e");
    app.handle_key(ctrl('u'));
    press(&mut app, "title = Two tickets in one");
    enter(&mut app);
    press(&mut app, "w");
    let text = render_ascii(&app, 80, 24).join("\n");
    assert!(text.contains("set deleted = false"), "{text}");
    assert!(
        text.contains("set title = \"Two tickets in one\""),
        "{text}"
    );
    enter(&mut app);
    let u = last_update(&app);
    assert_eq!(u.title.as_deref(), Some("Two tickets in one"));
    assert_eq!(
        choices(&u),
        vec![
            ("cf-5d1e2f3a4b5c".into(), ResolveChoice::Pick('b')),
            ("cf-cccccccccccc".into(), ResolveChoice::Edit),
        ]
    );
}

#[test]
fn skipped_resolutions_are_reported() {
    let mut app = review();
    // Someone else resolved it a moment ago; the fake reports it as skipped.
    app.backend_mut()
        .ticket_mut("mt-9a1cd")
        .unwrap()
        .conflicts
        .retain(|c| c.id != "cf-81d0c4a9e2b7");
    press(&mut app, "jmw");
    enter(&mut app);
    assert!(
        app.toasts()
            .contains(&"cf-81d0c4a9e2b7 already resolved".to_string()),
        "{:?}",
        app.toasts()
    );
}

#[test]
fn inbox_answer_an_option_or_write_one() {
    let mut app = app(project());
    press(&mut app, "i");
    enter(&mut app);
    assert_eq!(app.overlay_name(), Some("answer"));
    press(&mut app, "2");
    enter(&mut app);
    assert_eq!(
        app.backend().writes,
        vec![Write::Answer {
            ask: ASK_ID.into(),
            text: "doctor only".into()
        }]
    );
    assert_eq!(app.toast_text(), Some("answered q-3f9a0c2e: doctor only"));
    // The ask left the inbox; a new one gets a free answer.
    let mut a = ask();
    a.id = "bbbbbbbb5b6d7e8f9a0b1c2d3e4f5a6b/0".into();
    a.options.clear();
    app.backend_mut().asks.push(a);
    app.backend_mut().dirty = true;
    app.tick(now() + 2_000);
    press(&mut app, "g");
    enter(&mut app);
    press(&mut app, "0");
    assert_eq!(app.overlay_name(), Some("text"));
    press(&mut app, "Only doctor,");
    enter(&mut app);
    press(&mut app, "for now.");
    app.handle_key(ctrl('s'));
    assert_eq!(
        app.backend().writes[1],
        Write::Answer {
            ask: "bbbbbbbb5b6d7e8f9a0b1c2d3e4f5a6b/0".into(),
            text: "Only doctor,\nfor now.".into()
        }
    );
}

#[test]
fn inbox_opens_conflicts_and_tickets() {
    let mut app = app(project());
    press(&mut app, "i");
    // `o` on the ask opens its ticket.
    press(&mut app, "o");
    assert_eq!(app.current_ticket(), Some("mt-4hx2p"));
    esc(&mut app);
    // Tab to the conflicts; Enter opens the review on that conflict.
    app.handle_key(code(KeyCode::Tab));
    press(&mut app, "jj");
    enter(&mut app);
    assert_eq!(app.screen(), ScreenKind::Review);
    assert_eq!(app.current_ticket(), Some("mt-k3m9x"));
    esc(&mut app);
    app.handle_key(code(KeyCode::Tab));
    enter(&mut app);
    assert_eq!(app.screen(), ScreenKind::Detail);
    assert_eq!(app.current_ticket(), Some("mt-9a1cd"));
}

#[test]
fn inbox_approve_and_return() {
    let mut app = app(project());
    press(&mut app, "i");
    press(&mut app, "a");
    assert_eq!(app.toast_text(), Some("a approves a ticket in REVIEW"));
    press(&mut app, "G");
    press(&mut app, "a");
    let u = last_update(&app);
    assert_eq!(u.id, "mt-2b8xq");
    assert_eq!(u.status.as_deref(), Some("done"));
    press(&mut app, "G");
    press(&mut app, "R");
    assert_eq!(app.overlay_name(), Some("text"));
    press(&mut app, "Needs tests.");
    app.handle_key(ctrl('s'));
    let u = last_update(&app);
    assert_eq!(u.id, "mt-9a1cd");
    assert_eq!(u.status.as_deref(), Some("todo"));
    assert_eq!(u.comment.as_deref(), Some("Needs tests."));
}

#[test]
fn inbox_bulk_keep_ours_theirs() {
    let mut app = app(project());
    press(&mut app, "i");
    press(&mut app, "O");
    assert_eq!(app.overlay_name(), Some("bulk"));
    let text = render_ascii(&app, 80, 24).join("\n");
    assert!(
        text.contains("Take ours for: 3 conflicts on 2 tickets."),
        "{text}"
    );
    enter(&mut app);
    let ups = app.backend().updates();
    assert_eq!(ups.len(), 2);
    assert_eq!(ups[0].id, "mt-9a1cd");
    assert_eq!(
        choices(ups[0]),
        vec![
            ("cf-0d4e7a11b9c3".into(), ResolveChoice::Pick('a')),
            ("cf-81d0c4a9e2b7".into(), ResolveChoice::Pick('a')),
        ]
    );
    assert_eq!(ups[1].id, "mt-k3m9x");
    assert_eq!(app.toast_text(), Some("wrote 2 changes of 2"));

    // Keep, with a conflict that T can't take: skipped and listed.
    let mut b = project();
    for c in &mut b.ticket_mut("mt-k3m9x").unwrap().conflicts[0].candidates {
        c.ours = true;
    }
    let mut app = common::app(b);
    press(&mut app, "iT");
    let text = render_ascii(&app, 100, 24).join("\n");
    assert!(
        text.contains("Take theirs for: 2 conflicts on 1 ticket."),
        "{text}"
    );
    assert!(
        text.contains("cf-3a9c1e0b2d4f  mt-k3m9x  no candidate from elsewhere"),
        "{text}"
    );
    esc(&mut app);
    assert!(app.backend().updates().is_empty());
    press(&mut app, "M");
    enter(&mut app);
    let ups = app.backend().updates();
    assert_eq!(ups.len(), 2);
    assert!(ups.iter().all(|u| {
        u.resolutions
            .iter()
            .all(|r| r.choice == ResolveChoice::Keep)
    }));
}

#[test]
fn sync_runs_in_the_background_and_shows_its_steps() {
    let mut b = project();
    b.sync_result = Ok(SyncReport {
        committed: 1,
        pushed: 1,
        ..SyncReport::default()
    });
    let mut app = app(b);
    press(&mut app, "s");
    assert!(app.sync_running());
    app.sync_progress("push (try 2/5)");
    let got = render_ascii(&app, 120, 16);
    assert!(got[14].contains("syncing: push (try 2/5)"), "{}", got[14]);
    // `s` during a sync shows its step.
    press(&mut app, "s");
    assert_eq!(app.toast_text(), Some("sync running: push (try 2/5)"));
    let job = app.take_sync_job().unwrap();
    let r = job.run(&|_| {});
    app.sync_finished(r);
    assert!(!app.sync_running());
    assert_eq!(app.overlay_name(), Some("sync"));
    // Nothing new to review: the box closes by itself after five seconds.
    app.tick(now() + 5_100);
    assert_eq!(app.overlay_name(), None);
}

#[test]
fn sync_with_new_conflicts_offers_the_review() {
    let mut b = project();
    b.sync_result = Ok(SyncReport {
        new_conflicts: vec!["cf-3a9c1e0b2d4f".into()],
        ..SyncReport::default()
    });
    let mut app = app(b);
    press(&mut app, "s");
    let job = app.take_sync_job().unwrap();
    app.sync_finished(job.run(&|_| {}));
    app.tick(now() + 6_000);
    // It stays: there is something to review.
    assert_eq!(app.overlay_name(), Some("sync"));
    press(&mut app, "i");
    assert_eq!(app.screen(), ScreenKind::Review);
    assert_eq!(app.current_ticket(), Some("mt-k3m9x"));
}

#[test]
fn sync_failure_shows_git_output_and_s_retries() {
    let mut b = project();
    b.sync_result = Ok(SyncReport {
        status: SyncStatus::Offline,
        message: Some("could not reach origin".into()),
        git_stderr: vec!["fatal: unable to access 'https://example.org/'".into()],
        ..SyncReport::default()
    });
    let mut app = app(b);
    press(&mut app, "s");
    let job = app.take_sync_job().unwrap();
    app.sync_finished(job.run(&|_| {}));
    let text = render_ascii(&app, 100, 24).join("\n");
    assert!(text.contains("Sync failed"), "{text}");
    assert!(text.contains("fatal: unable to access"), "{text}");
    assert!(text.contains("s retry"), "{text}");
    press(&mut app, "s");
    assert!(app.take_sync_job().is_some());
    // An error from the backend is a box too.
    app.sync_finished(Err(UiError::new("E_SYNC", "the remote kept changing")));
    let text = render_ascii(&app, 100, 24).join("\n");
    assert!(text.contains("E_SYNC: the remote kept changing"), "{text}");
}

#[test]
fn remote_invalid_banner_and_status() {
    let mut b = project();
    b.status.remote_invalid = Some(2);
    let app = app(b);
    let got = render_ascii(&app, 120, 18);
    assert!(
        got[1].contains(
            "The remote has 2 invalid change files; nothing was merged and local data is safe."
        ),
        "{}",
        got[1]
    );
    assert!(got[16].contains("REMOTE INVALID"), "{}", got[16]);
}

#[test]
fn read_only_refuses_writes() {
    let mut b = project();
    b.status.trusted = false;
    b.gate = matyan_tui::model::Gate::Untrusted(Default::default());
    let mut app = app(b);
    press(&mut app, "r");
    press(&mut app, "]");
    assert_eq!(
        app.toast_text(),
        Some("read-only: this project is not trusted on this machine")
    );
    press(&mut app, "!o");
    press(&mut app, "w");
    assert!(app.toast_text().unwrap().starts_with("read-only"));
    assert!(app.backend().writes.is_empty());
    let _ = json!(null);
}
