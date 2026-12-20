//! Generated views and hand-edited views (format.md section 12, runtime.md section 15).

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use common::Fixture;
use matyan_engine::*;
use serde_json::Value;

fn view_path(e: &Engine, id: &str) -> PathBuf {
    e.views_dir().join(format!("{id}.md"))
}

/// Writes a hand edit and dates it in the past, so it isn't "too young" (1 second rule).
fn hand_edit(path: &Path, f: impl FnOnce(String) -> String) {
    let text = std::fs::read_to_string(path).unwrap();
    std::fs::write(path, f(text)).unwrap();
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(5))
        .unwrap();
}

fn newest_change(f: &Fixture) -> Value {
    f.change_files()
        .into_iter()
        .map(|(_, v)| v)
        .max_by_key(|v| {
            v["hlc"]
                .as_str()
                .unwrap()
                .parse::<matyan_core::Hlc>()
                .unwrap()
        })
        .unwrap()
}

#[test]
fn views_are_generated_and_stable() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let dep = e
        .create(&CreateRequest {
            title: "The dependency".into(),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    let id = e
        .create(&CreateRequest {
            title: "Awkward: title # with \"quotes\"".into(),
            description: Some("Body line\n".into()),
            labels: vec!["core".into(), "m1".into()],
            deps: vec![dep.clone()],
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    e.comment(&id, "A note", None).unwrap();
    let path = view_path(&e, &id);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with(&format!("---\nid: {id}\n")), "{text}");
    assert!(
        text.contains("title: \"Awkward: title # with \\\"quotes\\\"\"\n"),
        "{text}"
    );
    assert!(text.contains("labels: [core, m1]\n"));
    assert!(text.contains(&format!("deps: [{dep}]\n")));
    assert!(text.contains("assignee: null\n"));
    assert!(text.contains("claim: null\n"));
    assert!(text.contains("## Description\nBody line\n\n## Notes\n### "));
    assert!(
        text.contains("laptop/alice comment\n    A note\n"),
        "{text}"
    );
    let index = std::fs::read_to_string(e.views_dir().join("INDEX.md")).unwrap();
    assert!(index.contains(&format!("| [{id}]({id}.md) |")));
    assert!(e.views_dir().join(".generated.json").exists());

    // Regenerating rewrites nothing.
    let before = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    let r = e.regenerate_all_views().unwrap();
    assert_eq!(r.written, 0, "{r:?}");
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        before
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);

    // A deleted ticket's view is removed; a deleted view is regenerated.
    e.update(&UpdateRequest {
        id: dep.clone(),
        deleted: Some(true),
        ..Default::default()
    })
    .unwrap();
    assert!(!view_path(&e, &dep).exists());
    std::fs::remove_file(&path).unwrap();
    e.list(&ListFilter::default()).unwrap();
    // Deleting a view never deletes a ticket.
    assert!(!e.ticket(&id).unwrap().ticket.deleted);
    e.comment(&id, "regenerate", None).unwrap();
    assert!(path.exists());
}

#[test]
fn note_bodies_that_look_like_headings_stay_in_the_notes() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = e
        .create(&CreateRequest {
            title: "Headings everywhere".into(),
            description: Some("Intro\n## Notes\nThe description's own heading.\n".into()),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    e.comment(&id, "## Notes\n## Description\n\n---\nnot a heading", None)
        .unwrap();
    let path = view_path(&e, &id);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains(" comment\n    ## Notes\n    ## Description\n\n    ---\n    not a heading\n"),
        "{text}"
    );
    // The description ends at the last `## Notes` line: the section heading, not a note's.
    let notes_at = text.rfind("\n## Notes\n").unwrap();
    assert!(
        text[notes_at..]
            .lines()
            .skip(2)
            .all(|l| !l.starts_with("## ")),
        "{text}"
    );
    // A hand edit of the description is read back exactly, with the notes untouched.
    hand_edit(&path, |t| {
        t.replacen(
            "The description's own heading.\n",
            "The description's own heading, edited.\n",
            1,
        )
    });
    e.list(&ListFilter::default()).unwrap();
    let t = e.ticket(&id).unwrap();
    assert_eq!(
        t.description,
        "Intro\n## Notes\nThe description's own heading, edited.\n"
    );
    assert_eq!(t.notes.len(), 1);
}

#[test]
fn a_hand_edit_becomes_one_change() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let dep = e
        .create(&CreateRequest {
            title: "Dep".into(),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    let id = e
        .create(&CreateRequest {
            title: "Edit me".into(),
            description: Some("first\n".into()),
            labels: vec!["core".into()],
            deps: vec![dep.clone()],
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    let path = view_path(&e, &id);
    hand_edit(&path, |t| {
        t.replace("title: Edit me", "title: Edited by hand")
            .replace("labels: [core]", "labels: [core, ux]")
            .replace(&format!("deps: [{dep}]"), "deps: []")
            .replace("first\n", "first\nsecond\n")
    });
    let before = f.change_files().len();
    // The next operation ingests it.
    let t = e.ticket(&id).unwrap();
    assert_eq!(t.ticket.title, "Edited by hand");
    assert_eq!(t.ticket.labels, vec!["core", "ux"]);
    assert!(t.ticket.deps.is_empty());
    assert_eq!(t.description, "first\nsecond\n");
    assert_eq!(f.change_files().len(), before + 1, "one change");
    let change = newest_change(&f);
    assert_eq!(change["actor"]["via"], "view");
    let types: Vec<&str> = change["ops"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["t"].as_str().unwrap())
        .collect();
    assert_eq!(types, vec!["set", "add", "remove", "desc"]);
    // The view was regenerated, and isn't an edit any more.
    let regenerated = std::fs::read_to_string(&path).unwrap();
    assert!(regenerated.contains("title: Edited by hand"));
    let n = f.change_files().len();
    e.list(&ListFilter::default()).unwrap();
    assert_eq!(f.change_files().len(), n);
}

#[test]
fn the_stale_view_rule_and_read_only_parts() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = e
        .create(&CreateRequest {
            title: "Original".into(),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    let path = view_path(&e, &id);
    // Another process changes the title and doesn't regenerate this worktree's views.
    let mut opts = f.options(None);
    opts.views = false;
    let mut other = Engine::open(opts).unwrap();
    other
        .update(&UpdateRequest {
            id: id.clone(),
            title: Some("Changed elsewhere".into()),
            ..Default::default()
        })
        .unwrap();
    // Meanwhile the human edits the old view: title and priority, and the read-only claim line.
    hand_edit(&path, |t| {
        t.replace("title: Original", "title: Edited in the view")
            .replace("priority: 2", "priority: 0")
            .replace("claim: null", "claim: me forever")
    });
    let t = e.ticket(&id).unwrap();
    // The title changed in the state since generation: not written. The priority was.
    assert_eq!(t.ticket.title, "Changed elsewhere");
    assert_eq!(t.ticket.priority, Some(0));
    let reports = e.take_view_reports();
    assert!(
        reports
            .iter()
            .any(|r| r.kind == ViewReportKind::Rejected && r.field.as_deref() == Some("title")),
        "{reports:?}"
    );
    assert!(
        reports
            .iter()
            .any(|r| r.kind == ViewReportKind::Ignored && r.field.as_deref() == Some("claim")),
        "{reports:?}"
    );
    // The view now shows the state.
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("title: Changed elsewhere"), "{text}");
    assert!(text.contains("claim: null"));
}

#[test]
fn human_only_statuses_in_views_are_not_applied_for_agents() {
    let f = Fixture::dir_mode();
    let mut alice = f.human();
    alice
        .config_set("human_only", serde_json::json!(["done"]))
        .unwrap();
    let id = alice
        .create(&CreateRequest {
            title: "Agent edits".into(),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    let mut agent = f.agent("claude-code", "s1");
    let path = view_path(&agent, &id);
    hand_edit(&path, |t| {
        t.replace("status: todo", "status: done")
            .replace("type: task", "type: bug")
    });
    let t = agent.ticket(&id).unwrap();
    assert_eq!(t.ticket.status.as_deref(), Some("todo"));
    assert_eq!(t.ticket.ticket_type.as_deref(), Some("bug"));
    let reports = agent.take_view_reports();
    let rej = reports
        .iter()
        .find(|r| r.kind == ViewReportKind::Rejected)
        .unwrap();
    assert_eq!(rej.field.as_deref(), Some("status"));
    assert!(
        rej.message()
            .starts_with(&format!("view_rejected {id}: status done not applied"))
    );
}

#[test]
fn an_unparsable_view_is_reported_and_left_alone() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = e
        .create(&CreateRequest {
            title: "Broken view".into(),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    let path = view_path(&e, &id);
    hand_edit(&path, |t| t.replacen("---\n", "", 1));
    let broken = std::fs::read_to_string(&path).unwrap();
    e.list(&ListFilter::default()).unwrap();
    let w = e.take_warnings();
    assert!(
        w.iter().any(|w| w.message.contains("could not be parsed")),
        "{w:?}"
    );
    // Writes don't overwrite it.
    e.comment(&id, "still broken", None).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
    // Fixed by deleting it: regenerated.
    std::fs::remove_file(&path).unwrap();
    e.comment(&id, "again", None).unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().starts_with("---\n"));
}

#[test]
fn edits_wait_while_the_project_is_untrusted() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = e
        .create(&CreateRequest {
            title: "Waits".into(),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    let path = view_path(&e, &id);
    e.revoke_trust().unwrap();
    hand_edit(&path, |t| t.replace("title: Waits", "title: Waited"));
    let mut e = f.human();
    assert_eq!(e.ticket(&id).unwrap().ticket.title, "Waits");
    e.trust().unwrap();
    assert_eq!(e.ticket(&id).unwrap().ticket.title, "Waited");
}

#[test]
fn the_editor_buffer_round_trip() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = e
        .create(&CreateRequest {
            title: "In the editor".into(),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    let buf = e.edit_buffer(&id).unwrap();
    let edited = buf.text.replace("priority: 2", "priority: 1");
    let reports = e.apply_edit_buffer(&buf, &edited).unwrap();
    assert!(reports.iter().any(|r| r.kind == ViewReportKind::Ingested));
    assert_eq!(e.ticket(&id).unwrap().ticket.priority, Some(1));
    assert!(newest_change(&f)["actor"].get("via").is_none());
}
