//! Key handling on the board and the ticket detail, driven with synthetic keys against the
//! fake backend.

mod common;

use common::*;
use matyan_core::query::Category;
use matyan_tui::fake::{FakeBackend, Write};
use matyan_tui::model::{ClaimInfo, FieldInfo, KnownProject};
use matyan_tui::{App, ScreenKind, Start, UiError, render_ascii};
use ratatui::crossterm::event::KeyCode;
use serde_json::json;

#[test]
fn cursor_moves_by_column_and_row() {
    let mut app = app(project());
    assert_eq!(app.selected_ticket(), Some("mt-k3m9x"));
    press(&mut app, "j");
    assert_eq!(app.selected_ticket(), Some("mt-v7c2d"));
    press(&mut app, "G");
    assert_eq!(app.selected_ticket(), Some("mt-q8w3e"));
    // Each column keeps its own row.
    press(&mut app, "l");
    assert_eq!(app.selected_ticket(), Some("mt-7f3k9"));
    press(&mut app, "G");
    assert_eq!(app.selected_ticket(), Some("mt-p0qrs"));
    press(&mut app, "h");
    assert_eq!(app.selected_ticket(), Some("mt-q8w3e"));
    press(&mut app, "lg");
    assert_eq!(app.selected_ticket(), Some("mt-7f3k9"));
    app.handle_key(code(KeyCode::Right));
    app.handle_key(code(KeyCode::Right));
    assert_eq!(app.selected_ticket(), Some("mt-9a1cd"));
    app.handle_key(code(KeyCode::Tab));
    // No column past REVIEW while DONE is hidden.
    assert_eq!(app.selected_ticket(), Some("mt-9a1cd"));
    press(&mut app, "h");
    assert_eq!(app.selected_ticket(), Some("mt-4hx2p"));
}

#[test]
fn enter_opens_the_ticket_and_esc_goes_back() {
    let mut app = app(project());
    enter(&mut app);
    assert_eq!(app.screen(), ScreenKind::Detail);
    assert_eq!(app.current_ticket(), Some("mt-k3m9x"));
    esc(&mut app);
    assert_eq!(app.screen(), ScreenKind::Board);
    enter(&mut app);
    press(&mut app, "q");
    assert_eq!(app.screen(), ScreenKind::Board);
    press(&mut app, "q");
    assert!(app.should_quit());
}

#[test]
fn next_status_writes_one_update_and_follows_the_ticket() {
    let mut app = app(project());
    press(&mut app, "]");
    let ups = app.backend().updates();
    assert_eq!(ups.len(), 1);
    assert_eq!(ups[0].id, "mt-k3m9x");
    assert_eq!(ups[0].status.as_deref(), Some("in_progress"));
    assert_eq!(category_of(app.backend(), "mt-k3m9x"), Category::Active);
    // The cursor follows our own move.
    assert_eq!(app.selected_ticket(), Some("mt-k3m9x"));
    assert_eq!(app.toast_text(), Some("updated mt-k3m9x"));
    press(&mut app, "[");
    assert_eq!(app.backend().updates()[1].status.as_deref(), Some("todo"));
    press(&mut app, "[");
    assert_eq!(app.toast_text(), Some("already the first status"));
    assert_eq!(app.backend().updates().len(), 2);
}

#[test]
fn writing_a_conflicted_field_says_it_resolved_the_conflict() {
    let mut app = app(project());
    // mt-k3m9x has a priority conflict: setting the priority resolves it implicitly.
    press(&mut app, "p2");
    assert_eq!(app.backend().updates()[0].priority, Some(2));
    assert!(
        app.toasts()
            .contains(&"this also resolved cf-3a9c1e0b2d4f".to_string()),
        "{:?}",
        app.toasts()
    );
}

#[test]
fn move_menu_writes_the_chosen_status() {
    let mut app = app(project());
    press(&mut app, "m");
    assert_eq!(app.overlay_name(), Some("move"));
    press(&mut app, "jjj");
    enter(&mut app);
    assert_eq!(app.overlay_name(), None);
    assert_eq!(app.backend().updates()[0].status.as_deref(), Some("review"));
    // Esc closes without writing.
    press(&mut app, "m");
    esc(&mut app);
    assert_eq!(app.backend().updates().len(), 1);
}

#[test]
fn agent_mode_refuses_human_only_statuses() {
    let mut b = project();
    human_only_done(&mut b);
    b.status.agent_mode = true;
    let mut app = app(b);
    press(&mut app, "lll"); // mt-9a1cd, in review
    press(&mut app, "]"); // review -> done, human-only
    assert!(app.backend().updates().is_empty());
    assert!(
        app.toast_text()
            .unwrap()
            .contains("only a human may set done")
    );
    // The status bar says so.
    let got = render_ascii(&app, 120, 16);
    assert!(got[14].contains("agent mode"), "{}", got[14]);
    // A human may.
    let mut b = project();
    human_only_done(&mut b);
    let mut app = common::app(b);
    press(&mut app, "lll]");
    assert_eq!(app.backend().updates()[0].status.as_deref(), Some("done"));
}

#[test]
fn backend_errors_show_on_the_toast_line_and_locks_in_a_box() {
    let mut b = project();
    b.fail_next = Some(UiError::new("E_CYCLE", "mt-k3m9x would depend on itself"));
    let mut app = app(b);
    press(&mut app, "]");
    assert_eq!(
        app.toast_text(),
        Some("E_CYCLE: mt-k3m9x would depend on itself")
    );
    app.backend_mut().fail_next = Some(UiError::new("E_LOCKED", "the write lock is busy"));
    press(&mut app, "]");
    assert_eq!(app.overlay_name(), Some("message"));
    let text = render_ascii(&app, 80, 24).join("\n");
    assert!(text.contains("The write lock is busy"));
    press(&mut app, "x");
    assert_eq!(app.overlay_name(), None);
}

#[test]
fn claim_release_and_takeover() {
    let mut app = app(project());
    press(&mut app, "C");
    assert!(matches!(
        &app.backend().writes[0],
        Write::Claim { id, takeover: false } if id == "mt-k3m9x"
    ));
    press(&mut app, "C");
    assert!(matches!(&app.backend().writes[1], Write::Release(id) if id == "mt-k3m9x"));
    // mt-7f3k9 is held by an agent: C asks before taking it over.
    press(&mut app, "l");
    press(&mut app, "C");
    assert_eq!(app.overlay_name(), Some("confirm"));
    press(&mut app, "n");
    assert_eq!(app.backend().writes.len(), 2);
    press(&mut app, "Cy");
    assert!(matches!(
        &app.backend().writes[2],
        Write::Claim { id, takeover: true } if id == "mt-7f3k9"
    ));
}

#[test]
fn delete_asks_first() {
    let mut app = app(project());
    press(&mut app, "D");
    assert_eq!(app.overlay_name(), Some("confirm"));
    let text = render_ascii(&app, 80, 24).join("\n");
    assert!(text.contains("delete mt-k3m9x"), "{text}");
    press(&mut app, "y");
    assert_eq!(app.backend().updates()[0].deleted, Some(true));
    // Deleted tickets leave the board; the filter `deleted` lists them.
    assert_ne!(app.selected_ticket(), Some("mt-k3m9x"));
    press(&mut app, "/");
    press(&mut app, "deleted");
    enter(&mut app);
    assert_eq!(app.selected_ticket(), Some("mt-k3m9x"));
    // Esc clears the filter.
    esc(&mut app);
    assert_ne!(app.selected_ticket(), Some("mt-k3m9x"));
}

fn filter(app: &mut App<FakeBackend>, f: &str) {
    press(app, "/");
    app.handle_key(ctrl('u'));
    press(app, f);
    enter(app);
}

#[test]
fn filter_by_label_words_and_markers() {
    let mut app = app(project());
    filter(&mut app, "l:core");
    let got = render_ascii(&app, 77, 16);
    assert!(
        got[2].contains("TODO 0") && got[2].contains("REVIEW 1"),
        "{}",
        got[2]
    );
    assert!(got[14].contains("filter: l:core"), "{}", got[14]);
    filter(&mut app, "!");
    let got = render_ascii(&app, 77, 16);
    assert!(
        got[2].contains("TODO 1") && got[2].contains("REVIEW 1"),
        "{}",
        got[2]
    );
    filter(&mut app, "schema");
    let got = render_ascii(&app, 77, 16);
    assert!(
        got[2].contains("REVIEW 1") && got[2].contains("TODO 0"),
        "{}",
        got[2]
    );
    assert_eq!(app.selected_ticket(), None);
    filter(&mut app, "@laptop/claude-code");
    let got = render_ascii(&app, 77, 16);
    assert!(
        got[2].contains("ACTIVE 1") && got[2].contains("REVIEW 1"),
        "{}",
        got[2]
    );
    esc(&mut app);
    let got = render_ascii(&app, 77, 16);
    assert!(got[2].contains("TODO 3"));
}

#[test]
fn new_ticket_form_creates_and_selects_it() {
    let mut app = app(project());
    press(&mut app, "n");
    assert_eq!(app.overlay_name(), Some("new"));
    // Enter without a title is refused.
    enter(&mut app);
    assert_eq!(app.toast_text(), Some("a title is required"));
    press(&mut app, "Write the TUI");
    app.handle_key(code(KeyCode::Tab));
    press(&mut app, "task");
    app.handle_key(code(KeyCode::Tab));
    press(&mut app, "1");
    app.handle_key(code(KeyCode::Tab));
    press(&mut app, "ui, m6");
    app.handle_key(code(KeyCode::Tab));
    app.handle_key(code(KeyCode::Right));
    app.handle_key(ctrl('e'));
    let req = app.take_editor_request().expect("the editor opens");
    assert_eq!(req.text, "");
    app.finish_editor(Ok("Board and inbox.\n".into()));
    enter(&mut app);
    let Write::Create(t) = &app.backend().writes[0] else {
        panic!("{:?}", app.backend().writes);
    };
    assert_eq!(t.title, "Write the TUI");
    assert_eq!(t.ticket_type.as_deref(), Some("task"));
    assert_eq!(t.priority, Some(1));
    assert_eq!(t.labels, vec!["ui", "m6"]);
    assert_eq!(t.status.as_deref(), Some("in_progress"));
    assert_eq!(t.description.as_deref(), Some("Board and inbox.\n"));
    assert_eq!(app.selected_ticket(), Some("mt-new1"));
}

#[test]
fn done_columns_toggle() {
    let mut app = app(project());
    press(&mut app, ".");
    press(&mut app, "llll");
    assert_eq!(app.selected_ticket(), Some("mt-d0001"));
    press(&mut app, ".");
    assert_eq!(app.selected_ticket(), Some("mt-k3m9x"));
}

#[test]
fn detail_title_prompt_writes_the_title() {
    let mut app = app(project());
    enter(&mut app);
    press(&mut app, "t");
    assert_eq!(app.overlay_name(), Some("prompt"));
    let text = render_ascii(&app, 80, 24).join("\n");
    assert!(
        text.contains("> Merge3 test vectors from format.md 8.5"),
        "{text}"
    );
    app.handle_key(ctrl('u'));
    press(&mut app, "Merge3 vectors");
    enter(&mut app);
    assert_eq!(
        app.backend().updates()[0].title.as_deref(),
        Some("Merge3 vectors")
    );
    let got = render_ascii(&app, 77, 22);
    assert!(got[2].starts_with("| Merge3 vectors "), "{}", got[2]);
}

#[test]
fn detail_stale_write_asks_before_overwriting() {
    let mut app = app(project());
    enter(&mut app);
    press(&mut app, "t");
    // Someone else changes the title while the prompt is open.
    {
        let t = app.backend_mut().ticket_mut("mt-k3m9x").unwrap();
        t.fields.insert(
            "title".into(),
            FieldInfo {
                value: json!("Their title"),
                actor: "desk/claude-code#zz".into(),
                hlc: hlc(12, 20, 9, 49),
            },
        );
        t.summary.title = "Their title".into();
    }
    app.handle_key(ctrl('u'));
    press(&mut app, "Mine");
    enter(&mut app);
    assert_eq!(app.overlay_name(), Some("confirm"));
    let text = render_ascii(&app, 120, 24).join("\n");
    assert!(
        text.contains(
            "title changed to Their title by desk/claude-code#zz while you were editing; \
             write Mine anyway? y/N"
        ),
        "{text}"
    );
    press(&mut app, "y");
    assert_eq!(app.backend().updates()[0].title.as_deref(), Some("Mine"));
}

#[test]
fn detail_description_edit_keeps_the_base() {
    let mut app = app(project());
    press(&mut app, "lll");
    enter(&mut app);
    press(&mut app, "e");
    let req = app.take_editor_request().expect("editor");
    assert!(req.text.starts_with("Generate HLCs"));
    // A refresh while editing doesn't change the base.
    app.backend_mut()
        .ticket_mut("mt-9a1cd")
        .unwrap()
        .description_head = Some("ffffffffffffffffffffffffffffffff".into());
    app.backend_mut().dirty = true;
    app.tick(now() + 2_500);
    app.finish_editor(Ok(format!("{}\n- [ ] one more", req.text)));
    let u = app.backend().updates()[0].clone();
    let d = u.description.unwrap();
    assert_eq!(d.base.as_deref(), Some("5863fa6b85651ef0daf64a4be6c1df6e"));
    assert!(d.text.ends_with("- [ ] one more"));
    // An unchanged text writes nothing.
    press(&mut app, "e");
    let req = app.take_editor_request().unwrap();
    app.finish_editor(Ok(req.text));
    assert_eq!(app.backend().updates().len(), 1);
    assert_eq!(app.toast_text(), Some("description unchanged"));
}

#[test]
fn detail_comment_labels_deps_links_assignee() {
    let mut app = app(project());
    press(&mut app, "lll");
    enter(&mut app);
    press(&mut app, "c");
    assert_eq!(app.overlay_name(), Some("text"));
    press(&mut app, "First line");
    enter(&mut app);
    press(&mut app, "second");
    app.handle_key(ctrl('s'));
    assert_eq!(
        app.backend().updates()[0].comment.as_deref(),
        Some("First line\nsecond")
    );
    press(&mut app, "l");
    app.handle_key(ctrl('u'));
    press(&mut app, "+ui -m1");
    enter(&mut app);
    assert_eq!(app.backend().updates()[1].labels, vec!["+ui", "-m1"]);
    press(&mut app, "l");
    app.handle_key(ctrl('u'));
    press(&mut app, "core, x");
    enter(&mut app);
    assert_eq!(app.backend().updates()[2].labels, vec!["-ui", "+x"]);
    press(&mut app, "d");
    app.handle_key(ctrl('u'));
    press(&mut app, "+mt-k3m9x");
    enter(&mut app);
    assert_eq!(app.backend().updates()[3].deps, vec!["+mt-k3m9x"]);
    press(&mut app, "L");
    app.handle_key(ctrl('u'));
    press(&mut app, "-discovered_from:mt-7f3k9");
    enter(&mut app);
    assert_eq!(
        app.backend().updates()[4].links,
        vec!["-discovered_from:mt-7f3k9"]
    );
    press(&mut app, "a");
    press(&mut app, "desk/ghevond");
    enter(&mut app);
    assert_eq!(
        app.backend().updates()[5].assignee,
        Some(Some("desk/ghevond".into()))
    );
    press(&mut app, "a");
    app.handle_key(ctrl('u'));
    enter(&mut app);
    assert_eq!(app.backend().updates()[6].assignee, Some(None));
}

#[test]
fn detail_copy_restore_view_edit_and_notes() {
    let mut app = app(project());
    press(&mut app, "lll");
    enter(&mut app);
    press(&mut app, "y");
    assert_eq!(app.take_clipboard().as_deref(), Some("mt-9a1cd"));
    press(&mut app, "U");
    assert_eq!(app.toast_text(), Some("mt-9a1cd is not deleted"));
    press(&mut app, "E");
    let req = app.take_editor_request().unwrap();
    assert!(req.text.starts_with("# HLC generation"));
    app.finish_editor(Ok(req.text.replace("review", "in_progress")));
    assert!(matches!(&app.backend().writes[0], Write::View { id, .. } if id == "mt-9a1cd"));
    // The focus starts on the description; Tab goes to the notes; Enter opens the newest.
    app.handle_key(code(KeyCode::Tab));
    enter(&mut app);
    assert_eq!(app.overlay_name(), Some("message"));
    let text = render_ascii(&app, 80, 24).join("\n");
    assert!(text.contains("Wait for the index schema first."), "{text}");
    esc(&mut app);
    press(&mut app, "R");
    assert_eq!(app.screen(), ScreenKind::Review);
}

#[test]
fn refresh_keeps_the_cursor_and_says_where_the_ticket_went() {
    let mut app = app(project());
    assert_eq!(app.selected_ticket(), Some("mt-k3m9x"));
    {
        let b = app.backend_mut();
        let t = b.ticket_mut("mt-k3m9x").unwrap();
        t.summary.status = "review".into();
        t.summary.category = Category::Review;
        t.summary.status_by = Some(LAPTOP_AGENT.into());
        t.summary.updated = Some(hlc(12, 20, 9, 51));
        b.dirty = true;
    }
    // Nothing before two seconds.
    app.tick(now() + 1_000);
    assert_eq!(app.selected_ticket(), Some("mt-k3m9x"));
    app.tick(now() + 2_100);
    // The cursor stays in TODO, at the same row.
    assert_eq!(app.selected_ticket(), Some("mt-v7c2d"));
    assert_eq!(
        app.toast_text(),
        Some("mt-k3m9x moved to REVIEW by laptop/claude-code#k3m9x2tw")
    );
    // The toast goes after four seconds.
    app.tick(now() + 7_000);
    assert_eq!(app.toast_text(), None);
}

#[test]
fn refresh_announces_new_asks_and_claims_one_at_a_time() {
    let mut app = app(project());
    {
        let b = app.backend_mut();
        let mut a = ask();
        a.id = "aaaaaaaa5b6d7e8f9a0b1c2d3e4f5a6b/0".into();
        a.question = "Ship it?".into();
        b.asks.push(a);
        let t = b.ticket_mut("mt-v7c2d").unwrap();
        t.claim = Some(ClaimInfo {
            holder: LAPTOP_AGENT.into(),
            lease_ends_ms: now() + 600_000,
        });
        b.dirty = true;
    }
    app.tick(now() + 2_000);
    let toasts = app.toasts();
    assert!(
        toasts.contains(&"new ask q-aaaaaaaa on mt-4hx2p: Ship it?".to_string()),
        "{toasts:?}"
    );
    assert!(
        toasts.contains(&format!("mt-v7c2d claimed by {LAPTOP_AGENT}")),
        "{toasts:?}"
    );
    assert_eq!(app.toast_text(), Some(toasts[0].as_str()));
    app.tick(now() + 6_100);
    assert_eq!(app.toast_text(), Some(toasts[1].as_str()));
    // `r` refreshes at once.
    press(&mut app, "r");
    assert_eq!(app.toast_text(), Some("refreshed"));
}

#[test]
fn detail_marks_fields_someone_else_changed() {
    let mut app = app(project());
    press(&mut app, "lll");
    enter(&mut app);
    {
        let b = app.backend_mut();
        let t = b.ticket_mut("mt-9a1cd").unwrap();
        t.fields.get_mut("priority").unwrap().value = json!(1);
        t.fields.get_mut("priority").unwrap().actor = DESK.into();
        t.summary.priority = Some(1);
        b.dirty = true;
    }
    app.tick(now() + 2_000);
    let got = render_ascii(&app, 77, 22);
    assert!(got[3].contains("priority* p1"), "{}", got[3]);
}

#[test]
fn start_screens() {
    let a = common::app(project()).with_start(Start::Inbox);
    assert_eq!(a.screen(), ScreenKind::Inbox);
    let a = common::app(project()).with_start(Start::Conflicts);
    assert_eq!(a.screen(), ScreenKind::Review);
    assert_eq!(a.current_ticket(), Some("mt-9a1cd"));
    let a = common::app(project()).with_start(Start::Ticket("mt-2b8xq".into()));
    assert_eq!(a.screen(), ScreenKind::Detail);
    assert_eq!(a.current_ticket(), Some("mt-2b8xq"));
}

#[test]
fn ctrl_c_quits() {
    let mut app = app(project());
    app.handle_key(ctrl('c'));
    assert!(app.should_quit());
}

#[test]
fn project_switch() {
    let mut b = project();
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
    let mut app = app(b);
    press(&mut app, "lP");
    assert_eq!(app.overlay_name(), Some("projects"));
    press(&mut app, "j");
    enter(&mut app);
    assert_eq!(app.backend().switched, vec!["/b/.matyan.toml"]);
    assert_eq!(app.screen(), ScreenKind::Board);
    assert_eq!(app.selected_ticket(), Some("mt-k3m9x"));
}
