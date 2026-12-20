//! Regression tests of the TUI review (part 10): every screen and box at every size, Unicode
//! and untrusted text, text inputs, boxes kept open on failure, staged choices never dropped
//! without asking, a stale save box, refresh errors and the timed refresh of hand-edited views.

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use common::*;
use matyan_engine::{CreateRequest, Engine, InitOptions, OpenOptions};
use matyan_store::Env;
use matyan_tui::fake::FakeBackend;
use matyan_tui::model::{
    ConflictInfo, ConflictKind, Gate, InvalidData, InvalidFile, KnownProject, NoteInfo, SyncReport,
    SyncStatus, TrustInfo,
};
use matyan_tui::{
    App, EngineBackend, OptionsFn, ResolveChoice, ScreenKind, Start, TicketUpdate, UiError,
    render_ascii, render_buffer,
};
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::KeyCode;
use ratatui::style::Modifier;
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

fn two_projects(b: &mut FakeBackend) {
    b.projects = vec![
        KnownProject {
            project: "matyan".into(),
            prefix: "mt".into(),
            manifest: "/a/.matyan.toml".into(),
            current: true,
        },
        KnownProject {
            project: "other".into(),
            prefix: "ot".into(),
            manifest: "/b/.matyan.toml".into(),
            current: false,
        },
    ];
}

/// The `(x, y)` of the first cell drawn reversed (the text cursor) on row `y`, right of `x0`.
fn cursor_on_row(buf: &Buffer, y: u16, x0: u16) -> Option<u16> {
    (x0..buf.area.right()).find(|&x| buf[(x, y)].modifier.contains(Modifier::REVERSED))
}

/// The row whose text contains `needle`.
fn row_with(lines: &[String], needle: &str) -> Option<usize> {
    lines.iter().position(|l| l.contains(needle))
}

// ------------------------------------------------------------------ keys and boxes

#[test]
fn ctrl_c_quits_from_a_box() {
    let mut app = app(project());
    press(&mut app, "/");
    assert_eq!(app.overlay_name(), Some("prompt"));
    app.handle_key(ctrl('c'));
    assert!(app.should_quit());
}

#[test]
fn ctrl_c_in_a_box_still_asks_before_dropping_staged_choices() {
    let mut app = review();
    press(&mut app, "o");
    press(&mut app, "?");
    app.handle_key(ctrl('c'));
    assert!(!app.should_quit());
    assert_eq!(app.overlay_name(), Some("confirm"));
    press(&mut app, "y");
    assert!(app.should_quit());
}

#[test]
fn a_paste_is_text_not_keys() {
    let mut app = app(project());
    press(&mut app, "/");
    app.handle_paste("merge3\nDy");
    assert_eq!(app.overlay_name(), Some("prompt"));
    assert!(app.backend().writes.is_empty());
    enter(&mut app);
    let text = render_ascii(&app, 80, 24).join("\n");
    assert!(text.contains("filter: merge3 Dy"), "{text}");
    // Outside an input a paste does nothing.
    app.handle_paste("Dy");
    assert_eq!(app.overlay_name(), None);
    assert!(app.backend().writes.is_empty());
}

#[test]
fn a_paste_into_a_text_box_keeps_its_lines() {
    let mut app = app(project()).with_start(Start::Ticket("mt-9a1cd".into()));
    press(&mut app, "c");
    app.handle_paste("first\r\nsecond\tline\u{1b}[31m");
    app.handle_key(ctrl('s'));
    let u = last_update(&app);
    assert_eq!(u.comment.as_deref(), Some("first\nsecond line[31m"));
}

#[test]
fn a_label_list_keeps_labels_added_meanwhile() {
    let mut app = app(project()).with_start(Start::Ticket("mt-9a1cd".into()));
    press(&mut app, "l");
    // Someone else adds a label while the prompt is open.
    app.backend_mut()
        .ticket_mut("mt-9a1cd")
        .unwrap()
        .summary
        .labels
        .push("x".into());
    // The list shown, with one label removed.
    app.handle_key(ctrl('u'));
    press(&mut app, "core");
    enter(&mut app);
    let u = app.backend().updates()[0].clone();
    assert_eq!(u.labels, vec!["-m1"]);
}

#[test]
fn a_long_description_scrolls_to_its_end() {
    let mut b = project();
    let long: Vec<String> = (0..300).map(|i| format!("w{i:03}")).collect();
    b.ticket_mut("mt-k3m9x").unwrap().description = long.join(" ");
    let mut app = app(b);
    enter(&mut app);
    assert_eq!(app.screen(), ScreenKind::Detail);
    let before = render_ascii(&app, 80, 24).join("\n");
    assert!(!before.contains("w299"), "{before}");
    press(&mut app, "G");
    let after = render_ascii(&app, 80, 24).join("\n");
    assert!(after.contains("w299"), "{after}");
}

#[test]
fn a_failed_comment_keeps_its_text() {
    let mut app = app(project()).with_start(Start::Ticket("mt-9a1cd".into()));
    press(&mut app, "c");
    press(&mut app, "Not lost.");
    app.backend_mut().fail_next = Some(UiError::new("E_LOCKED", "the write lock is busy"));
    app.handle_key(ctrl('s'));
    // The lock box of ui.md section 9; the comment comes back when it closes.
    assert_eq!(app.overlay_name(), Some("message"));
    esc(&mut app);
    assert_eq!(app.overlay_name(), Some("text"));
    // Another error is a toast over the box.
    app.backend_mut().fail_next = Some(UiError::new("E_NOT_FOUND", "gone"));
    app.handle_key(ctrl('s'));
    assert_eq!(app.overlay_name(), Some("text"));
    assert!(app.toast_text().unwrap().starts_with("E_NOT_FOUND"));
    app.handle_key(ctrl('s'));
    assert_eq!(app.overlay_name(), None);
    let u = app.backend().updates()[0].clone();
    assert_eq!(u.comment.as_deref(), Some("Not lost."));
}

#[test]
fn a_failed_create_keeps_the_form() {
    let mut app = app(project());
    press(&mut app, "n");
    press(&mut app, "Keep me");
    app.backend_mut().fail_next = Some(UiError::new("E_LOCKED", "the write lock is busy"));
    enter(&mut app);
    assert_eq!(app.overlay_name(), Some("message"));
    press(&mut app, "x");
    assert_eq!(app.overlay_name(), Some("new"));
    let text = render_ascii(&app, 80, 24).join("\n");
    assert!(text.contains("Keep me"), "{text}");
    enter(&mut app);
    assert_eq!(app.overlay_name(), None);
    assert_eq!(app.backend().created, 1);
}

/// `statuses` may be an empty list (format.md section 9): the form's status field must not
/// index it.
#[test]
fn the_new_ticket_form_survives_a_project_without_statuses() {
    let mut b = project();
    b.settings.statuses = Vec::new();
    let mut app = app(b);
    press(&mut app, "n");
    for _ in 0..4 {
        app.handle_key(code(KeyCode::Tab));
    }
    app.handle_key(code(KeyCode::Left));
    app.handle_key(code(KeyCode::Right));
    assert_eq!(app.overlay_name(), Some("new"));
    let _ = render_ascii(&app, 80, 24);
}

#[test]
fn a_refresh_never_replaces_an_open_box() {
    let mut app = app(project());
    press(&mut app, "/");
    app.backend_mut().fail_refresh = Some(UiError::new("E_LOCKED", "the write lock is busy"));
    app.tick(now() + 2_000);
    assert_eq!(app.overlay_name(), Some("prompt"));
    // Another error is shown once, not every two seconds.
    app.backend_mut().fail_refresh = Some(UiError::new("E_INTERNAL", "disk"));
    let disk = |app: &App<FakeBackend>| app.toasts().iter().filter(|t| t.contains("disk")).count();
    app.tick(now() + 4_000);
    assert_eq!(disk(&app), 1, "{:?}", app.toasts());
    app.tick(now() + 6_000);
    assert_eq!(disk(&app), 1, "{:?}", app.toasts());
    // The toast expires, and the same error doesn't come back.
    app.tick(now() + 8_000);
    app.tick(now() + 10_000);
    assert_eq!(disk(&app), 0, "{:?}", app.toasts());
    assert_eq!(app.overlay_name(), Some("prompt"));
}

#[test]
fn a_failed_read_after_a_write_never_says_nothing_was_written() {
    let mut app = app(project());
    app.backend_mut().fail_snapshot = Some(UiError::new("E_LOCKED", "the write lock is busy"));
    press(&mut app, "]");
    assert_eq!(app.backend().updates().len(), 1);
    assert_eq!(app.overlay_name(), None);
    assert!(
        app.toasts().iter().any(|t| t.starts_with("E_LOCKED")),
        "{:?}",
        app.toasts()
    );
}

#[test]
fn switching_projects_asks_before_dropping_staged_choices() {
    let mut b = project();
    two_projects(&mut b);
    let mut app = app(b);
    press(&mut app, "!oP");
    press(&mut app, "j");
    enter(&mut app);
    assert_eq!(app.overlay_name(), Some("confirm"));
    assert!(app.backend().switched.is_empty());
    press(&mut app, "y");
    assert_eq!(app.backend().switched, vec!["/b/.matyan.toml"]);
}

// ------------------------------------------------------------------ the conflict review

#[test]
fn saving_part_of_a_review_reports_no_resolution_elsewhere() {
    let mut app = review();
    // Keep the status row only: the description row stays, and so does the review.
    press(&mut app, "mw");
    enter(&mut app);
    assert_eq!(app.current_ticket(), Some("mt-9a1cd"));
    assert!(
        !app.toasts()
            .iter()
            .any(|t| t.contains("resolved elsewhere")),
        "{:?}",
        app.toasts()
    );
}

#[test]
fn deleting_a_ticket_keeps_its_claim_conflict() {
    let mut b = project();
    let t = b.ticket_mut("mt-v7c2d").unwrap();
    t.conflicts = vec![claim_conflict(), priority_conflict()];
    t.conflicts[1].ticket = "mt-v7c2d".into();
    t.conflicts[1].id = "cf-777777777777".into();
    let mut app = app(b);
    press(&mut app, "!]]");
    assert_eq!(app.current_ticket(), Some("mt-v7c2d"));
    press(&mut app, "Dw");
    enter(&mut app);
    let u = last_update(&app);
    assert_eq!(u.deleted, Some(true));
    // A claim can't be resolved with `edit` (mcp.md section 3.7); deleting keeps it.
    assert!(
        choices(&u).contains(&("cf-c1a1c1a1c1a1".into(), ResolveChoice::Keep)),
        "{:?}",
        choices(&u)
    );
}

#[test]
fn a_failed_read_keeps_the_review_and_its_choices() {
    let mut app = review();
    press(&mut app, "o");
    // The read of the ticket fails for a moment (a busy lock in the read's own refresh).
    app.backend_mut().fail_ticket = Some(UiError::new("E_LOCKED", "the write lock is busy"));
    app.backend_mut().dirty = true;
    app.tick(now() + 2_000);
    assert_eq!(app.screen(), ScreenKind::Review);
    assert_eq!(app.current_ticket(), Some("mt-9a1cd"));
    app.backend_mut().fail_ticket = None;
    press(&mut app, "w");
    assert_eq!(app.overlay_name(), Some("save"));
}

/// The save box lists every op that will be written (ui.md section 6.4). A refresh while it is
/// open that clears a staged choice (here a new conflict on the same field) makes that list
/// stale: Enter must not write the choice the human can no longer see.
#[test]
fn a_save_box_made_stale_by_a_refresh_writes_nothing() {
    let mut app = review();
    press(&mut app, "ow");
    assert_eq!(app.overlay_name(), Some("save"));
    let mut newer = status_conflict();
    newer.id = "cf-aaaaaaaaaaaa".into();
    newer.candidates[1].op = format!("{:032x}/1", now());
    app.backend_mut()
        .ticket_mut("mt-9a1cd")
        .unwrap()
        .conflicts
        .push(newer);
    app.backend_mut().dirty = true;
    app.tick(now() + 2_000);
    assert_eq!(app.overlay_name(), Some("save"));
    enter(&mut app);
    assert!(
        app.backend().updates().is_empty(),
        "{:?}",
        app.backend().updates()
    );
    assert_eq!(app.screen(), ScreenKind::Review);
    assert!(
        app.toasts().iter().any(|t| t.contains("press w again")),
        "{:?}",
        app.toasts()
    );
    // The human chooses again and saves what the box shows.
    press(&mut app, "ow");
    enter(&mut app);
    let u = last_update(&app);
    assert_eq!(
        choices(&u),
        vec![("cf-0d4e7a11b9c3".into(), ResolveChoice::Pick('a'))]
    );
}

/// A delete conflict has a candidate per concurrent change, and the engine labels candidates
/// past `z` as `aa`, `ab`, ...: a pick of the 28th must not be sent as `z` (another candidate).
#[test]
fn a_candidate_past_z_is_never_picked_as_z() {
    let mut b = project();
    let mut candidates: Vec<_> = (0..27)
        .map(|i| {
            let mut e = candidate(DESK, false, hlc(12, 20, 8, i));
            e.summary = "status".into();
            e
        })
        .collect();
    let mut d = candidate(LAPTOP_AGENT, true, hlc(12, 20, 9, 0));
    d.deletes = true;
    candidates.push(d);
    let del = ConflictInfo {
        id: "cf-5d1e2f3a4b5c".into(),
        kind: ConflictKind::Delete,
        ticket: "mt-v7c2d".into(),
        candidates,
        result: Some(27),
        deleted_now: true,
        ..ConflictInfo::default()
    };
    b.ticket_mut("mt-v7c2d").unwrap().conflicts = vec![del];
    let mut app = app(b);
    press(&mut app, "!]]");
    assert_eq!(app.current_ticket(), Some("mt-v7c2d"));
    // `o` (keep deleted: the delete is ours) names candidate ab.
    press(&mut app, "o");
    assert!(
        app.toast_text().unwrap().contains("--pick ab"),
        "{:?}",
        app.toasts()
    );
    press(&mut app, "w");
    assert_eq!(app.overlay_name(), None);
    assert!(app.backend().updates().is_empty());
    // Nor in the inbox's `O`: it is skipped, with the reason.
    press(&mut app, "iO");
    let text = render_ascii(&app, 100, 30).join("\n");
    assert!(text.contains("past z"), "{text}");
}

// ------------------------------------------------------------------ inbox and sync

#[test]
fn bulk_failures_are_reported() {
    let mut app = app(project());
    press(&mut app, "iM");
    app.backend_mut().fail_next = Some(UiError::new("E_CYCLE", "boom"));
    enter(&mut app);
    let toasts = app.toasts();
    assert_eq!(toasts[0], "wrote 1 change of 2");
    assert!(
        toasts.contains(&"mt-9a1cd: E_CYCLE: boom".to_string()),
        "{toasts:?}"
    );
}

#[test]
fn the_sync_box_asks_before_dropping_staged_choices() {
    let mut app = app(project());
    press(&mut app, "!]");
    assert_eq!(app.current_ticket(), Some("mt-k3m9x"));
    press(&mut app, "o");
    app.sync_finished(Ok(SyncReport {
        new_conflicts: vec!["cf-0d4e7a11b9c3".into()],
        ..SyncReport::default()
    }));
    press(&mut app, "i");
    assert_eq!(app.overlay_name(), Some("confirm"));
    assert_eq!(app.current_ticket(), Some("mt-k3m9x"));
    press(&mut app, "n");
    assert_eq!(app.current_ticket(), Some("mt-k3m9x"));
}

#[test]
fn a_queued_sync_box_gets_its_five_seconds() {
    let mut app = app(project());
    press(&mut app, "?");
    app.sync_finished(Ok(SyncReport::default()));
    assert_eq!(app.overlay_name(), Some("help"));
    // The help box closes long after the sync ended; the sync box then shows for 5 seconds.
    app.set_now(now() + 30_000);
    esc(&mut app);
    assert_eq!(app.overlay_name(), Some("sync"));
    app.tick(now() + 30_250);
    assert_eq!(app.overlay_name(), Some("sync"));
    app.tick(now() + 35_100);
    assert_eq!(app.overlay_name(), None);
}

// ------------------------------------------------------------------ text inputs, Unicode

/// A line of `n` CJK characters, two cells each.
fn cjk(n: usize) -> String {
    "漢字".chars().cycle().take(n).collect()
}

#[test]
fn a_prompt_keeps_the_cursor_visible_with_wide_characters() {
    let mut b = project();
    let title = format!("{}末", cjk(79));
    b.ticket_mut("mt-9a1cd").unwrap().summary.title = title.clone();
    b.ticket_mut("mt-9a1cd")
        .unwrap()
        .fields
        .get_mut("title")
        .unwrap()
        .value = json!(title);
    let mut app = app(b).with_start(Start::Ticket("mt-9a1cd".into()));
    press(&mut app, "t");
    assert_eq!(app.overlay_name(), Some("prompt"));
    let buf = render_buffer(&app, 80, 24);
    let lines = render_ascii(&app, 80, 24);
    let y = row_with(&lines, "| > ").unwrap_or_else(|| panic!("{}", lines.join("\n"))) as u16;
    let x0 = lines[y as usize].find('|').unwrap() as u16;
    let cx = cursor_on_row(&buf, y, x0).expect("a cursor on the input row");
    // The last character, just left of the cursor, is visible: wide characters take two cells.
    assert_eq!(buf[(cx - 2, y)].symbol(), "末", "{}", lines[y as usize]);
}

#[test]
fn a_long_title_in_the_new_ticket_form_stays_visible() {
    let mut app = app(project());
    press(&mut app, "n");
    press(&mut app, &"a".repeat(70));
    press(&mut app, "XYZ");
    let lines = render_ascii(&app, 80, 24);
    let y = row_with(&lines, "> title").expect("the title row");
    assert!(lines[y].contains("aXYZ"), "{}", lines[y]);
    let buf = render_buffer(&app, 80, 24);
    assert!(cursor_on_row(&buf, y as u16, 20).is_some(), "{}", lines[y]);
}

#[test]
fn a_long_line_in_a_text_box_keeps_the_cursor_visible() {
    let mut app = app(project()).with_start(Start::Ticket("mt-9a1cd".into()));
    press(&mut app, "c");
    press(&mut app, &format!("{}END", "word ".repeat(30)));
    let lines = render_ascii(&app, 80, 24);
    let y = row_with(&lines, "END").expect("the end of the line is visible");
    let buf = render_buffer(&app, 80, 24);
    // The box's left border, then the cursor (the line under it may have reversed cells).
    let x0 = lines[y].find('|').unwrap() as u16;
    let cx = cursor_on_row(&buf, y as u16, x0).expect("a cursor");
    assert_eq!(buf[(cx - 1, y as u16)].symbol(), "D", "{}", lines[y]);
}

/// A box clears what is under it, styles included: the reversed section title of the detail
/// screen doesn't show through the comment box.
#[test]
fn a_box_hides_the_styles_under_it() {
    let mut app = app(project()).with_start(Start::Ticket("mt-9a1cd".into()));
    press(&mut app, "c");
    let lines = render_ascii(&app, 80, 24);
    let buf = render_buffer(&app, 80, 24);
    let top = row_with(&lines, "Comment on").expect("the box's top line");
    let bottom = (top + 1..lines.len())
        .find(|&y| lines[y].contains("+------"))
        .expect("the box's bottom line");
    let left = lines[top + 1].find('|').unwrap() as u16;
    let right = lines[top + 1].rfind('|').unwrap() as u16;
    let mut reversed = Vec::new();
    for y in top as u16 + 1..bottom as u16 {
        for x in left + 1..right {
            if buf[(x, y)].modifier.contains(Modifier::REVERSED) {
                reversed.push((x, y));
            }
        }
    }
    // Only the text cursor.
    assert_eq!(reversed.len(), 1, "{reversed:?}\n{}", lines.join("\n"));
}

// ------------------------------------------------------------------ every size

/// Text that is hard to draw: wide, zero-width, combining, emoji sequences, terminal escapes.
const NASTY: &str = "漢字かな 👩‍👩‍👧‍👦 🇦🇲 e\u{301}\u{302} a\u{200b}b \u{202e}evil\u{202c} \
\u{1b}]52;c;ZXZpbA==\u{7}\u{1b}[2J\u{9b}31m\u{7f}\r\ttab";

fn nasty_project() -> FakeBackend {
    let mut b = project();
    two_projects(&mut b);
    b.status.remote_invalid = Some(2);
    b.status.clock_skew = true;
    let long = format!("{NASTY} {} {}", cjk(200), "x".repeat(300));
    for t in b.tickets.iter_mut() {
        t.summary.title = format!("{} {NASTY}", t.summary.title);
        t.summary.labels = vec![NASTY.into(), cjk(30)];
        t.description = format!("{long}\n- {long}\n\n{NASTY}");
        t.notes.push(NoteInfo {
            id: format!("{:032x}/0", now()),
            hlc: hlc(12, 20, 9, 0),
            actor: format!("laptop/{NASTY}"),
            kind: "comment".into(),
            body: long.clone(),
        });
        t.links = vec![format!("discovered_from:{NASTY}")];
        t.fields.insert("estimate".into(), field_info(json!(NASTY)));
    }
    for c in b.tickets.iter_mut().flat_map(|t| t.conflicts.iter_mut()) {
        for x in c.candidates.iter_mut() {
            x.actor = format!("{}{NASTY}", x.actor);
            x.machine = format!("{}{NASTY}", x.machine);
            if let Some(t) = &x.text {
                x.text = Some(format!("{t}{long}\n{NASTY}\n"));
            }
            if x.value.is_some() {
                x.value = Some(json!(format!("{NASTY}{}", cjk(40))));
            }
        }
        if let Some(d) = &mut c.desc {
            d.base = format!("{}{NASTY}\n", d.base);
        }
    }
    let t = b.ticket_mut("mt-v7c2d").unwrap();
    t.conflicts = vec![
        claim_conflict(),
        ConflictInfo {
            id: "cf-90b025a1ac45".into(),
            kind: ConflictKind::Cycle,
            ticket: "mt-v7c2d".into(),
            cycle: vec![
                ("mt-v7c2d".into(), "mt-q8w3e".into()),
                ("mt-q8w3e".into(), "mt-v7c2d".into()),
            ],
            ..ConflictInfo::default()
        },
    ];
    for a in b.asks.iter_mut() {
        a.question = format!("{} {long}", a.question);
        a.options = vec![NASTY.into(), cjk(80)];
        a.actor = format!("{}{NASTY}", a.actor);
    }
    b
}

fn field_info(v: serde_json::Value) -> matyan_tui::model::FieldInfo {
    matyan_tui::model::FieldInfo {
        value: v,
        actor: DESK.into(),
        hlc: hlc(12, 19, 20, 0),
    }
}

fn fresh() -> App<FakeBackend> {
    common::app(nasty_project())
}

/// Every screen and box, each reached by keys from a fresh app.
fn states() -> Vec<(&'static str, App<FakeBackend>)> {
    let keyed = |name: &'static str, keys: &str| {
        let mut a = fresh();
        press(&mut a, keys);
        (name, a)
    };
    let mut out = vec![
        keyed("board", ""),
        keyed("board closed", "."),
        keyed("filter", "/"),
        keyed("help", "?"),
        keyed("move", "m"),
        keyed("priority", "p"),
        keyed("delete", "D"),
        keyed("new", &format!("n{NASTY}")),
        keyed("projects", "P"),
        keyed("inbox", "i"),
        keyed("bulk", "iM"),
        keyed("review", "!"),
        keyed("review desc", "!j"),
        keyed("review markers", "!jv"),
        keyed("review diff", "!jvv"),
        keyed("save", "!ow"),
        keyed("review claim", "!]]"),
        keyed("cycle deps", "!]]jx"),
    ];
    assert_eq!(out.last().unwrap().1.overlay_name(), Some("cycle"));
    // Keys `press` can't type.
    let mut a = fresh();
    enter(&mut a);
    out.push(("detail", a));
    let mut a = fresh();
    enter(&mut a);
    a.handle_key(code(KeyCode::Tab));
    a.handle_key(code(KeyCode::Tab));
    out.push(("detail notes", a));
    let mut a = fresh();
    enter(&mut a);
    press(&mut a, "t");
    out.push(("title prompt", a));
    let mut a = fresh();
    enter(&mut a);
    press(&mut a, "c");
    a.handle_paste(&format!("{NASTY}\n{}\n{NASTY}", cjk(120)));
    out.push(("comment", a));
    let mut a = fresh();
    press(&mut a, "i");
    enter(&mut a);
    assert_eq!(a.overlay_name(), Some("answer"));
    out.push(("answer", a));
    let mut a = fresh();
    a.sync_finished(Ok(SyncReport {
        committed: 3,
        received: 7,
        new_conflicts: vec!["cf-0d4e7a11b9c3".into()],
        claims_lost: vec![NASTY.into()],
        warnings: vec![NASTY.into()],
        ..SyncReport::default()
    }));
    out.push(("sync", a));
    let mut a = fresh();
    a.sync_finished(Ok(SyncReport {
        status: SyncStatus::Auth,
        message: Some(NASTY.into()),
        git_stderr: vec![NASTY.into(), cjk(100)],
        ..SyncReport::default()
    }));
    out.push(("sync failed", a));
    let mut a = fresh();
    a.backend_mut().fail_next = Some(UiError::new("E_LOCKED", NASTY));
    press(&mut a, "]");
    assert_eq!(a.overlay_name(), Some("message"));
    out.push(("lock box", a));
    let mut b = nasty_project();
    b.gate = Gate::Untrusted(TrustInfo {
        project: NASTY.into(),
        prefix: "mt".into(),
        manifest: NASTY.into(),
        data: NASTY.into(),
        remote: Some(NASTY.into()),
        tickets: 87,
        context: Some(format!("{NASTY}\n{}", cjk(300))),
    });
    out.push(("trust", common::app(b)));
    let mut b = nasty_project();
    b.gate = Gate::Invalid(InvalidData {
        files: vec![InvalidFile {
            path: NASTY.into(),
            reason: cjk(200),
        }],
    });
    out.push(("invalid", common::app(b)));
    out
}

#[test]
fn every_screen_and_box_draws_at_every_size() {
    let widths = [
        0u16, 1, 2, 3, 5, 9, 10, 11, 19, 20, 21, 24, 33, 47, 60, 79, 80, 81, 133,
    ];
    let heights = [0u16, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 13, 17, 23, 24, 25, 40];
    for (name, app) in states() {
        for &w in &widths {
            for &h in &heights {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    render_buffer(&app, w, h)
                }));
                assert!(r.is_ok(), "{name} panicked at {w}x{h}");
            }
        }
    }
}

#[test]
fn untrusted_text_never_draws_a_control_character() {
    for (name, app) in states() {
        let buf = render_buffer(&app, 133, 40);
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                let s = buf[(x, y)].symbol();
                assert!(
                    !s.chars().any(|c| c.is_control()),
                    "{name}: {s:?} at {x},{y}"
                );
            }
        }
    }
}

// ------------------------------------------------------------------ the engine adapter

struct Project {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    env: Env,
}

impl Project {
    fn new() -> Project {
        let tmp = tempfile::tempdir().unwrap();
        let base = matyan_store::fsutil::canonicalize(tmp.path()).unwrap();
        let root = base.join("demo");
        std::fs::create_dir_all(&root).unwrap();
        let env = Env {
            matyan_home: Some(base.join("home")),
            matyan_machine: Some("laptop".into()),
            matyan_human: Some("alice".into()),
            ..Env::default()
        };
        let p = Project {
            _tmp: tmp,
            root,
            env,
        };
        Engine::init(
            InitOptions {
                project: Some("demo".into()),
                prefix: Some("mt".into()),
                data: Some("dir:.matyan-data".into()),
                dir: None,
            },
            p.options(),
        )
        .expect("init");
        p
    }

    fn options(&self) -> OpenOptions {
        OpenOptions::with_env(&self.root, self.env.clone())
    }

    fn options_fn(&self) -> OptionsFn {
        let root = self.root.clone();
        let env = self.env.clone();
        Arc::new(move || OpenOptions::with_env(&root, env.clone()))
    }

    fn engine(&self) -> Engine {
        Engine::open(self.options()).expect("open")
    }

    fn backend(&self) -> EngineBackend {
        EngineBackend::open(self.options_fn()).expect("open the backend")
    }
}

#[test]
fn a_hand_edited_view_shows_after_the_timed_refresh() {
    let p = Project::new();
    let mut e = p.engine();
    let c = e
        .create(&CreateRequest {
            title: "Warn on clock skew".into(),
            ..CreateRequest::default()
        })
        .unwrap();
    let id = c.ticket.id.clone();
    let view = e.views_dir().join(format!("{id}.md"));
    drop(e);
    let mut app = App::new(p.backend(), matyan_tui::now_ms());
    assert!(view.exists(), "no view at {}", view.display());
    // The human edits the view in an editor, outside the TUI.
    let text = std::fs::read_to_string(&view).unwrap();
    assert!(text.contains("Warn on clock skew"), "{text}");
    std::fs::write(
        &view,
        text.replace("Warn on clock skew", "Warn on clock skew, edited"),
    )
    .unwrap();
    // The engine leaves a view written less than a second ago for later (a half-saved editor
    // write): date this one two seconds back.
    std::fs::File::options()
        .write(true)
        .open(&view)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(2))
        .unwrap();
    app.tick(matyan_tui::now_ms() + 2_500);
    let screen = render_ascii(&app, 80, 22).join("\n");
    assert!(screen.contains("Warn on clock skew, edited"), "{screen}");
}
