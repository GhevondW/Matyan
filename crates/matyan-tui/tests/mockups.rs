//! Rendering tests: each screen of the mockup project, drawn on ratatui's `TestBackend`, is
//! compared with the ASCII mockup in `docs/spec/ui.md` (box lines as `+ - |`, `…` as `~`).
//! Deliberate deviations are applied to the expected text explicitly, with the reason.

mod common;

use common::*;
use matyan_tui::model::{
    CandidateInfo, ConflictInfo, ConflictKind, Gate, InvalidData, InvalidFile, SyncReport,
    TrustInfo,
};
use matyan_tui::{ScreenKind, render_ascii, render_buffer};
use ratatui::crossterm::event::KeyCode;
use ratatui::style::Color;

#[test]
fn board_matches_the_mockup() {
    let app = app(project());
    let got = render_ascii(&app, 77, 16);
    assert_lines(&got, &mockup(2));
}

#[test]
fn board_in_a_wider_terminal_keeps_four_columns() {
    let app = app(project());
    let got = render_ascii(&app, 100, 17);
    assert!(got[2].starts_with("| TODO 3"), "{}", got[2]);
    assert!(got[2].contains("| REVIEW 2"));
    assert_eq!(got[1].matches('+').count(), 5);
    assert_eq!(got[1].chars().count(), 100);
}

#[test]
fn board_with_done_columns_scrolls_sideways() {
    let mut app = app(project());
    press(&mut app, ".");
    let got = render_ascii(&app, 77, 17);
    // Four columns fit at 77; the cursor is in TODO, so TODO..REVIEW show.
    assert!(got[2].contains("TODO 3"));
    assert!(!got[2].contains("DONE"));
    assert!(!got[15].contains("done hidden"));
    press(&mut app, "llll");
    let got = render_ascii(&app, 77, 17);
    assert!(got[2].contains("DONE 9"), "{}", got[2]);
    assert!(!got[2].contains("TODO"));
}

#[test]
fn untrusted_status_bar_matches_the_mockup() {
    // ui.md section 2.1: the untrusted board's status bar. No closed tickets, so no
    // "done hidden" segment.
    let mut b = project();
    b.tickets.retain(|t| !t.summary.category.is_closed());
    b.status.pending = 0;
    b.status.ahead = Some(0);
    b.status.behind = Some(2);
    b.status.last_fetch_ms = Some(now() - 65 * 60_000);
    b.status.trusted = false;
    b.gate = Gate::Untrusted(TrustInfo::default());
    let mut app = app(b);
    press(&mut app, "r"); // read-only for now
    let got = render_ascii(&app, 77, 17);
    assert_lines(&got[15..16], &mockup(1));
    // In red.
    let buf = render_buffer(&app, 77, 17);
    let x = got[15].find("UNTRUSTED").unwrap() as u16;
    assert_eq!(buf[(x, 15)].fg, Color::Red);
}

#[test]
fn move_menu_matches_the_mockup() {
    let mut b = project();
    human_only_done(&mut b);
    let mut app = app(b);
    // mt-9a1cd: the first card of REVIEW.
    press(&mut app, "lll");
    assert_eq!(app.selected_ticket(), Some("mt-9a1cd"));
    press(&mut app, "m");
    press(&mut app, "kkkk");
    let got = render_ascii(&app, 77, 17);
    // The box is centered: 31 wide, 9 high.
    let boxed = crop(&got, 23, 4, 31, 9);
    assert_lines(&boxed, &mockup(3));
}

#[test]
fn detail_matches_the_mockup() {
    let mut b = project();
    b.status.pending = 0;
    b.status.ahead = Some(0);
    b.status.behind = Some(0);
    b.status.last_fetch_ms = Some(now() - 3 * 60_000);
    let mut app = app(b);
    press(&mut app, "lll");
    enter(&mut app);
    assert_eq!(app.screen(), ScreenKind::Detail);
    let got = render_ascii(&app, 77, 22);
    assert_lines(&got, &mockup(4));
}

#[test]
fn conflict_review_matches_the_mockup() {
    let mut app = app(project());
    press(&mut app, "!");
    assert_eq!(app.screen(), ScreenKind::Review);
    press(&mut app, "o");
    let got = render_ascii(&app, 77, 12);
    let mut want = mockup(5);
    // Deviation: the title is cut with an ellipsis and "ticket 1/2" is right-aligned, as on
    // every title bar; the mockup cuts the title at a word without a mark.
    want[0] =
        " matyan (mt)  CONFLICTS  mt-9a1cd HLC generation and clock-skew~   ticket 1/2".into();
    assert_lines(&got, &want);
}

#[test]
fn description_side_by_side_matches_the_mockup() {
    let mut app = app(project());
    press(&mut app, "!j");
    let got = render_ascii(&app, 77, 14);
    // Lines 5..14: the lower pane, the status line and the hints.
    assert_lines(&got[5..14], &mockup(6));
}

#[test]
fn description_views_switch_with_v() {
    let mut app = app(project());
    press(&mut app, "!jv");
    let got = render_ascii(&app, 77, 20);
    assert!(
        got[5].contains("description: merged with markers"),
        "{}",
        got[5]
    );
    let text = got.join("\n");
    assert!(
        text.contains("! <<<<<<< a laptop/claude-code#k3m9x2tw (ours)"),
        "{text}"
    );
    assert!(text.contains("! >>>>>>> b desk/ghevond (theirs)"));
    press(&mut app, "v");
    let got = render_ascii(&app, 77, 20);
    assert!(got[5].contains("vs base"), "{}", got[5]);
    let text = got.join("\n");
    assert!(
        text.contains("- - [ ] skew warning in doctor and"),
        "{text}"
    );
    assert!(text.contains("+ - [x] skew warning in doctor and"));
    press(&mut app, "v");
    let got = render_ascii(&app, 77, 14);
    assert_lines(&got[5..14], &mockup(6));
}

fn delete_project() -> matyan_tui::fake::FakeBackend {
    let mut b = project();
    let mut d = candidate(DESK, false, hlc(12, 20, 8, 30));
    d.deletes = true;
    d.summary = "delete".into();
    let mut e = candidate(LAPTOP_AGENT, true, hlc(12, 20, 8, 31));
    e.summary = "status".into();
    let c = ConflictInfo {
        id: "cf-5d1e2f3a4b5c".into(),
        kind: ConflictKind::Delete,
        ticket: "mt-7f3k9".into(),
        candidates: vec![d, e],
        result: Some(0),
        deleted_now: true,
        ..ConflictInfo::default()
    };
    let t = b.ticket_mut("mt-7f3k9").unwrap();
    t.summary.deleted = true;
    t.conflicts = vec![c];
    t.claim = None;
    b
}

#[test]
fn delete_conflict_matches_the_mockup() {
    let mut app = app(delete_project());
    // The delete conflict is on the third ticket of the review: mt-9a1cd, mt-7f3k9, mt-k3m9x
    // in ID order of the inbox: cf-0d4e (mt-9a1cd), cf-3a9c (mt-k3m9x), cf-5d1e (mt-7f3k9).
    press(&mut app, "!]]");
    assert_eq!(app.current_ticket(), Some("mt-7f3k9"));
    let got = render_ascii(&app, 77, 10);
    let want = mockup(7);
    // The box and its two rows.
    assert_lines(&got[4..8], &want[..4]);
    // The status line between the box and the hints is the review's (the mockup leaves it
    // out); then the hints.
    assert_eq!(got[8], " 1 conflict on this ticket; nothing staged");
    assert_lines(&got[9..10], &want[4..5]);
}

#[test]
fn save_confirmation_matches_the_mockup() {
    let mut app = app(project());
    press(&mut app, "!ojmw");
    assert_eq!(app.overlay_name(), Some("save"));
    let got = render_ascii(&app, 77, 24);
    let boxed = crop(&got, 3, 7, 70, 9);
    assert_lines(&boxed, &mockup(8));
}

#[test]
fn inbox_matches_the_mockup() {
    let mut b = project();
    b.status.pending = 0;
    b.status.ahead = Some(0);
    b.status.behind = Some(0);
    b.status.last_fetch_ms = Some(now() - 60_000);
    let mut app = app(b);
    press(&mut app, "i");
    assert_eq!(app.screen(), ScreenKind::Inbox);
    let got = render_ascii(&app, 77, 17);
    assert_lines(&got, &mockup(9));
}

#[test]
fn answer_box_matches_the_mockup() {
    let mut app = app(project());
    press(&mut app, "i");
    enter(&mut app);
    assert_eq!(app.overlay_name(), Some("answer"));
    press(&mut app, "2");
    let got = render_ascii(&app, 77, 24);
    let boxed = crop(&got, 4, 6, 68, 11);
    assert_lines(&boxed, &mockup(10));
}

#[test]
fn sync_box_matches_the_mockup() {
    let mut b = project();
    b.sync_result = Ok(SyncReport {
        committed: 3,
        pushed: 3,
        received: 7,
        received_tickets: vec!["a".into(), "b".into(), "c".into(), "d".into()],
        new_conflicts: vec!["cf-81d0c4a9e2b7".into()],
        ..SyncReport::default()
    });
    let mut app = app(b);
    press(&mut app, "s");
    let job = app.take_sync_job().expect("a sync job");
    let steps = std::sync::Mutex::new(Vec::new());
    let result = job.run(&|s: &str| steps.lock().unwrap().push(s.to_string()));
    assert_eq!(steps.lock().unwrap().len(), 4);
    app.sync_finished(result);
    let got = render_ascii(&app, 77, 24);
    let boxed = crop(&got, 12, 9, 52, 6);
    assert_lines(&boxed, &mockup(11));
}

#[test]
fn trust_screen_matches_the_mockup() {
    let mut b = project();
    b.gate = Gate::Untrusted(TrustInfo {
        project: "matyan".into(),
        prefix: "mt".into(),
        manifest: "/Users/me/src/other/.matyan.toml".into(),
        data: "repo:git@example.org:me/tickets.git#matyan".into(),
        remote: Some("git@example.org:me/tickets.git".into()),
        tickets: 87,
        context: Some(
            "Rust 2024, cargo workspace in crates/. Run `cargo test --workspace`\n\
             before every commit.\nThe docs are the source of truth."
                .into(),
        ),
    });
    let app = app(b);
    assert_eq!(app.screen(), ScreenKind::Trust);
    let got = render_ascii(&app, 77, 12);
    assert_lines(&got, &mockup(12));
}

#[test]
fn invalid_screen_matches_the_mockup() {
    let mut b = project();
    b.gate = Gate::Invalid(InvalidData {
        files: vec![
            InvalidFile {
                path: "ops/2026-12/20261220T084102117Z-0-5c0e9d7b31aa4f20b8c6d1e2f3a4b5c6.json"
                    .into(),
                reason: "the name doesn't match the content hash (local only, not committed)"
                    .into(),
            },
            InvalidFile {
                path: "ops/2026-12/20261220T090003001Z-0-a1b2c3d4e5f60718293a4b5c6d7e8f90.json"
                    .into(),
                reason: "v 2 is not supported by this matyan (0.1.0): upgrade matyan".into(),
            },
        ],
    });
    let app = app(b);
    assert_eq!(app.screen(), ScreenKind::Invalid);
    let got = render_ascii(&app, 77, 12);
    assert_lines(&got, &mockup(13));
}

#[test]
fn help_lists_the_keys_of_the_screen() {
    let mut app = app(project());
    press(&mut app, "?");
    let text = render_ascii(&app, 80, 40).join("\n");
    assert!(text.contains("Keys: board"));
    assert!(text.contains("show or hide DONE and CANCELLED"));
    assert!(text.contains("Everywhere"));
    esc(&mut app);
    press(&mut app, "!?");
    let text = render_ascii(&app, 80, 40).join("\n");
    assert!(text.contains("Keys: conflict review"));
    assert!(text.contains("force-release"));
}

#[test]
fn neither_candidate_local_uses_machines_and_numbers() {
    let mut b = project();
    let t = b.ticket_mut("mt-k3m9x").unwrap();
    for c in &mut t.conflicts[0].candidates {
        c.ours = false;
    }
    t.conflicts[0].candidates[0].machine = "ci".into();
    let mut app = app(b);
    press(&mut app, "!]");
    assert_eq!(app.current_ticket(), Some("mt-k3m9x"));
    let got = render_ascii(&app, 77, 12);
    assert!(
        got[2].contains("1 (ci)") && got[2].contains("2 (desk)"),
        "{}",
        got[2]
    );
    assert!(
        got[11].starts_with(" 1 ci  2 desk  m keep merged"),
        "{}",
        got[11]
    );
    press(&mut app, "o");
    assert!(
        app.toast_text().unwrap().contains("use 1 or 2"),
        "{:?}",
        app.toast_text()
    );
}

#[test]
fn small_terminal_does_not_panic() {
    let mut app = app(project());
    for (w, h) in [(10, 3), (20, 5), (40, 8), (80, 24)] {
        render_ascii(&app, w, h);
    }
    press(&mut app, "!");
    for (w, h) in [(10, 3), (20, 5), (40, 8), (80, 24)] {
        render_ascii(&app, w, h);
    }
    press(&mut app, "j");
    app.handle_key(code(KeyCode::Down));
    for (w, h) in [(21, 5), (40, 8), (80, 24)] {
        render_ascii(&app, w, h);
    }
    let _ = CandidateInfo::default();
}
