//! `Engine::import_tasks` (cli.md section 6.24, T-0069) over the fixtures in
//! `tests/fixtures/tasks/` (copies of real task files, a quoted title, an empty `depends_on`,
//! a fenced `## ` line), CRLF files, broken files, and this repository's real `tasks/`.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use common::{Fixture, copy_dir};
use matyan_engine::*;
use serde_json::{Value, json};

fn fixtures(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// A copy of a fixture directory inside the project, as `tasks/`.
fn tasks_copy(f: &Fixture, name: &str) -> PathBuf {
    let dir = f.root.join("tasks");
    copy_dir(&fixtures(name), &dir);
    dir
}

fn import(e: &mut Engine, dir: &Path) -> ImportResult {
    e.import_tasks(&ImportRequest {
        dir: dir.to_path_buf(),
        ..Default::default()
    })
    .unwrap()
}

fn file<'a>(r: &'a ImportResult, alias: &str) -> &'a matyan_engine::import::ImportedFile {
    r.files
        .iter()
        .find(|f| f.alias.as_deref() == Some(alias))
        .unwrap_or_else(|| panic!("{alias} not in {:?}", r.files))
}

fn change_count(f: &Fixture) -> usize {
    f.change_files().len()
}

#[test]
fn every_field_maps_as_the_spec_says() {
    let f = Fixture::dir_mode();
    let dir = tasks_copy(&f, "tasks");
    let mut e = f.human();
    let r = import(&mut e, &dir);
    assert_eq!(r.counts.created, 4, "{r:?}");
    assert_eq!(r.writes.len(), 4, "one change per file");
    assert_eq!(change_count(&f), 4);
    // README.md, BOARD.md and LOG.md are not task files.
    assert_eq!(r.files.len(), 4);
    assert!(r.invalid.is_empty());
    assert_eq!(
        r.warnings,
        ["T-0003 depends on T-0099, which matches no file and no alias; skipped"]
    );
    // The aliases work as IDs.
    let t1 = e.ticket("T-0001").unwrap();
    let t2 = e.ticket("T-0002").unwrap();
    let t3 = e.ticket("T-0003").unwrap();
    let t4 = e.ticket("T-0004").unwrap();
    assert_eq!(
        file(&r, "T-0001").ticket.as_deref(),
        Some(t1.ticket.id.as_str())
    );
    assert_eq!(file(&r, "T-0003").action, "created");

    assert_eq!(
        t1.ticket.title,
        "Bootstrap the repository skeleton and task tracking"
    );
    assert_eq!(t1.ticket.status.as_deref(), Some("done"));
    assert_eq!(t1.ticket.labels, ["milestone:P0"]);
    assert_eq!(t1.ticket.links, ["alias:T-0001"]);
    assert_eq!(t1.ticket.priority, Some(2));
    assert_eq!(t1.ticket.ticket_type.as_deref(), Some("task"));
    assert!(t1.description.starts_with("## Goal\nPhase 0 of the brief"));
    assert!(
        t1.description
            .contains("\n## Acceptance criteria\n- [x] `README.md`")
    );
    assert!(
        t1.description.ends_with("milestones `P0` to `P3`.\n"),
        "{:?}",
        t1.description
    );
    assert!(!t1.description.contains("## Handoff"));
    let h1: Vec<&NoteDto> = t1.notes.iter().filter(|n| n.kind == "handoff").collect();
    assert_eq!(h1.len(), 1);
    assert!(
        h1[0]
            .body
            .starts_with("Done. Gate 0 approved on 2026-12-20")
    );
    assert!(
        h1[0].body.ends_with("tasks/T-0001 to T-0013."),
        "{:?}",
        h1[0].body
    );

    // The quoted title, the deps (T-0099 skipped), the fenced line, the handoff.
    assert_eq!(t3.ticket.title, "Spec: the \"fold\" # rules");
    assert_eq!(t3.ticket.status.as_deref(), Some("in_progress"));
    let mut want = vec![t1.ticket.id.clone(), t2.ticket.id.clone()];
    want.sort();
    assert_eq!(t3.ticket.deps, want);
    assert!(
        t3.description
            .contains("```\n## Not a section (inside a code fence)\n```\n")
    );
    assert_eq!(
        t3.notes.last().unwrap().body,
        "Done: parser.\nNext: escapes."
    );
    let import = &t3.ticket.fields["import"];
    assert_eq!(import["source"], "tasks/T-0003-quoted-title.md");
    assert_eq!(import["created"], "2026-12-20");
    assert_eq!(import["updated"], "2026-12-21");
    assert_eq!(import["deps"], json!(["T-0001", "T-0002", "T-0099"]));
    assert_eq!(import["sha256"].as_str().unwrap().len(), 64);

    // An empty depends_on and an empty Handoff: no deps, no handoff note.
    assert!(t4.ticket.deps.is_empty());
    assert!(t4.notes.is_empty());
    assert_eq!(t4.ticket.category, Category::Review);
    assert_eq!(
        t4.description,
        "## Goal\nAn empty dependency list and a status in category review.\n\n## Acceptance criteria\n- [x] Written.\n\n## Notes\n"
    );
    // "Not started." is not a handoff either.
    let t2_handoffs = t2.notes.iter().filter(|n| n.kind == "handoff").count();
    assert_eq!(t2_handoffs, 1, "T-0002 has a real handoff");
    // Imported changes have ordinary, current HLCs.
    let created = t1
        .ticket
        .created
        .as_ref()
        .unwrap()
        .hlc
        .parse::<matyan_core::Hlc>()
        .unwrap();
    assert!(created.wall_ms + 60_000 > matyan_engine::clock::system_now_ms());
    // The review ticket is in the human's inbox.
    let inbox = e.inbox().unwrap();
    assert_eq!(inbox.review.len(), 1);
    assert_eq!(inbox.review[0].id, t4.ticket.id);
    // Ready work: nothing (T-0003 is in progress, the others are done or in review).
    assert_eq!(e.next(&NextQuery::default()).unwrap().ready, 0);
}

#[test]
fn a_second_import_writes_nothing_and_a_changed_file_writes_only_what_differs() {
    let f = Fixture::dir_mode();
    let dir = tasks_copy(&f, "tasks");
    let mut e = f.human();
    import(&mut e, &dir);
    let before = change_count(&f);
    let r = import(&mut e, &dir);
    assert_eq!(r.counts.unchanged, 4);
    assert_eq!(r.counts.created + r.counts.updated, 0);
    assert!(r.writes.is_empty());
    assert_eq!(change_count(&f), before);

    // In Matyan: a dependency and a label added by hand, and the title of T-0004 edited.
    let t3 = e.ticket("T-0003").unwrap().ticket.id;
    let t4 = e.ticket("T-0004").unwrap().ticket.id;
    let extra = e
        .create(&CreateRequest {
            title: "Added in Matyan".into(),
            ..Default::default()
        })
        .unwrap()
        .ticket
        .id;
    e.update(&UpdateRequest {
        id: t3.clone(),
        deps: vec![SetEdit::Add(extra.clone())],
        labels: vec![SetEdit::Add("core".into())],
        ..Default::default()
    })
    .unwrap();
    e.update(&UpdateRequest {
        id: t4.clone(),
        title: Some("Renamed in Matyan".into()),
        ..Default::default()
    })
    .unwrap();
    // An unchanged file leaves Matyan's edits alone.
    let r = import(&mut e, &dir);
    assert_eq!(r.counts.unchanged, 4);
    assert_eq!(e.ticket(&t4).unwrap().ticket.title, "Renamed in Matyan");

    // The file changes: status, milestone, depends_on (T-0002 out, T-0004 in), the Handoff.
    let path = dir.join("T-0003-quoted-title.md");
    let text = std::fs::read_to_string(&path).unwrap();
    let text = text
        .replace("status: in_progress", "status: review")
        .replace("milestone: M1", "milestone: M2")
        .replace(
            "depends_on: [T-0001, T-0002, T-0099]",
            "depends_on: [T-0001, T-0004]",
        )
        .replace("Next: escapes.", "Next: review.")
        .replace("updated: 2026-12-21", "updated: 2026-12-22");
    std::fs::write(&path, text).unwrap();
    let before = change_count(&f);
    let r = import(&mut e, &dir);
    assert_eq!(r.counts.updated, 1, "{r:?}");
    assert_eq!(r.counts.unchanged, 3);
    assert_eq!(change_count(&f), before + 1, "one change");
    let f3 = file(&r, "T-0003");
    assert_eq!(f3.action, "updated");
    assert_eq!(
        f3.changes,
        ["status", "labels", "deps", "handoff", "import"]
    );
    let w = &r.writes[0];
    assert_eq!(w.ticket.as_deref(), Some(t3.as_str()));
    assert!(
        w.items.contains(&"status in_progress->review".to_string()),
        "{w:?}"
    );
    assert!(
        w.items
            .contains(&"labels +milestone:M2 -milestone:M1".to_string()),
        "{w:?}"
    );
    let t = e.ticket(&t3).unwrap();
    assert_eq!(t.ticket.status.as_deref(), Some("review"));
    let mut labels = t.ticket.labels.clone();
    labels.sort();
    assert_eq!(labels, ["core", "milestone:M2"]);
    let t1 = e.ticket("T-0001").unwrap().ticket.id;
    let t2 = e.ticket("T-0002").unwrap().ticket.id;
    assert!(t.ticket.deps.contains(&t1));
    assert!(t.ticket.deps.contains(&t4));
    assert!(
        !t.ticket.deps.contains(&t2),
        "removed: the previous import added it"
    );
    assert!(t.ticket.deps.contains(&extra), "kept: added in Matyan");
    let handoffs: Vec<&NoteDto> = t.notes.iter().filter(|n| n.kind == "handoff").collect();
    assert_eq!(handoffs.len(), 2);
    assert_eq!(handoffs[1].body, "Done: parser.\nNext: review.");
    assert_eq!(t.ticket.fields["import"]["updated"], "2026-12-22");
    // The description didn't change, so no desc op was written.
    assert!(!w.items.contains(&"description".to_string()));

    // The title and the description: the file wins.
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        text.replace("so it is quoted.", "so it is quoted, and changed.")
            .replace(
                "title: \"Spec: the \\\"fold\\\" # rules\"",
                "title: Plain title now",
            ),
    )
    .unwrap();
    let r = import(&mut e, &dir);
    assert_eq!(
        file(&r, "T-0003").changes,
        ["title", "description", "import"]
    );
    let t = e.ticket(&t3).unwrap();
    assert_eq!(t.ticket.title, "Plain title now");
    assert!(t.description.contains("so it is quoted, and changed."));
    assert!(t.ticket.open_conflicts == 0);
    // And again: nothing.
    assert_eq!(import(&mut e, &dir).counts.unchanged, 4);
}

#[test]
fn crlf_files_read_as_lf() {
    let f = Fixture::dir_mode();
    let dir = tasks_copy(&f, "tasks");
    let path = dir.join("T-0003-quoted-title.md");
    let lf = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, lf.replace('\n', "\r\n")).unwrap();
    let mut e = f.human();
    import(&mut e, &dir);
    let t = e.ticket("T-0003").unwrap();
    assert!(!t.description.contains('\r'));
    assert_eq!(t.ticket.title, "Spec: the \"fold\" # rules");
    // The same file with LF endings is unchanged (the hash is over the LF text).
    std::fs::write(&path, lf).unwrap();
    assert_eq!(import(&mut e, &dir).counts.unchanged, 4);
}

#[test]
fn a_broken_file_imports_nothing_unless_skipped() {
    let f = Fixture::dir_mode();
    let dir = tasks_copy(&f, "tasks-invalid");
    let mut e = f.human();
    let err = e
        .import_tasks(&ImportRequest {
            dir: dir.clone(),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Arg);
    assert!(
        err.message
            .starts_with("2 task files can't be imported; nothing was imported:\n"),
        "{}",
        err.message
    );
    assert!(
        err.message.contains(
            "\n  tasks/T-0011-keys-out-of-order.md:3: the key `status` is out of order; \
             expected `title` here"
        ),
        "{}",
        err.message
    );
    assert!(
        err.message.contains("\n  tasks/T-0012-missing-handoff.md:"),
        "{}",
        err.message
    );
    assert!(err.message.contains("the section `## Handoff` is missing"));
    assert_eq!(
        err.hint.as_deref(),
        Some("fix the files, or import the others with --skip-invalid")
    );
    assert_eq!(change_count(&f), 0);

    let r = e
        .import_tasks(&ImportRequest {
            dir,
            skip_invalid: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.counts.created, 1);
    assert_eq!(r.counts.skipped, 2);
    assert_eq!(r.invalid.len(), 2);
    let bad = file(&r, "T-0011");
    assert_eq!(bad.action, "skipped");
    assert!(bad.reason.as_deref().unwrap().starts_with("line 3: "));
    assert_eq!(bad.ticket, None);
    assert!(e.ticket("T-0010").is_ok());
    assert_eq!(change_count(&f), 1);
    // An empty or missing directory is an argument error.
    let empty = f.root.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    for d in [empty, f.root.join("missing")] {
        let err = e
            .import_tasks(&ImportRequest {
                dir: d,
                ..Default::default()
            })
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Arg);
    }
}

#[test]
fn statuses_are_mapped_and_human_only_ones_refuse_agents() {
    let f = Fixture::dir_mode();
    let dir = tasks_copy(&f, "tasks");
    let mut e = f.human();
    // A project whose statuses differ from the task statuses.
    e.config_set(
        "statuses",
        json!([
            {"name": "open", "category": "todo"},
            {"name": "doing", "category": "active"},
            {"name": "waiting", "category": "review"},
            {"name": "closed", "category": "done"}
        ]),
    )
    .unwrap();
    e.config_set("default_status", json!("open")).unwrap();
    let base = change_count(&f);
    let err = import_err(&mut e, &dir, BTreeMap::new());
    assert!(
        err.contains("status done is not a status of this project (open, doing, waiting, closed); map it with --status-map done=<status>"),
        "{err}"
    );
    assert_eq!(change_count(&f), base);
    let map: BTreeMap<String, String> = [
        ("done", "closed"),
        ("in_progress", "doing"),
        ("review", "waiting"),
    ]
    .iter()
    .map(|(a, b)| (a.to_string(), b.to_string()))
    .collect();
    let r = e
        .import_tasks(&ImportRequest {
            dir: dir.clone(),
            status_map: map,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.counts.created, 4);
    assert_eq!(
        e.ticket("T-0001").unwrap().ticket.status.as_deref(),
        Some("closed")
    );

    // An agent may not import a human-only status.
    let g = Fixture::dir_mode();
    let gdir = tasks_copy(&g, "tasks");
    g.human().config_set("human_only", json!(["done"])).unwrap();
    let mut agent = g.agent("claude-code", "s1");
    let err = import_err(&mut agent, &gdir, BTreeMap::new());
    assert!(err.contains("only a human may set status done"), "{err}");
    assert_eq!(g.change_files().len(), 1, "only the config change");
    let mut human = g.human();
    assert_eq!(import(&mut human, &gdir).counts.created, 4);
}

fn import_err(e: &mut Engine, dir: &Path, map: BTreeMap<String, String>) -> String {
    e.import_tasks(&ImportRequest {
        dir: dir.to_path_buf(),
        status_map: map,
        ..Default::default()
    })
    .unwrap_err()
    .message
}

#[test]
fn dry_runs_deleted_tickets_and_untrusted_projects() {
    let f = Fixture::dir_mode();
    let dir = tasks_copy(&f, "tasks");
    let mut e = f.human();
    let r = e
        .import_tasks(&ImportRequest {
            dir: dir.clone(),
            dry_run: true,
            ..Default::default()
        })
        .unwrap();
    assert!(r.dry_run);
    assert_eq!(r.counts.created, 4);
    assert!(r.writes.is_empty());
    assert!(
        r.files
            .iter()
            .all(|f| f.ticket.is_none() && f.action == "created")
    );
    assert_eq!(change_count(&f), 0);
    import(&mut e, &dir);

    // A ticket deleted in Matyan is left alone, with a warning.
    let t4 = e.ticket("T-0004").unwrap().ticket.id;
    e.update(&UpdateRequest {
        id: t4.clone(),
        deleted: Some(true),
        ..Default::default()
    })
    .unwrap();
    let path = dir.join("T-0004-no-deps.md");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace("status: review", "status: done")).unwrap();
    let r = import(&mut e, &dir);
    assert_eq!(file(&r, "T-0004").action, "skipped");
    assert_eq!(r.counts.skipped, 1);
    assert!(
        r.warnings
            .iter()
            .any(|w| w.starts_with("T-0004: ") && w.contains("is deleted in Matyan; left alone")),
        "{:?}",
        r.warnings
    );
    assert!(e.ticket_state(&t4).unwrap().deleted());

    // A dry run shows the plan for a changed file without writing it.
    let path = dir.join("T-0001-bootstrap-repo.md");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace("status: done", "status: todo")).unwrap();
    let before = change_count(&f);
    let r = e
        .import_tasks(&ImportRequest {
            dir: dir.clone(),
            dry_run: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(file(&r, "T-0001").action, "updated");
    assert_eq!(file(&r, "T-0001").changes, ["status", "import"]);
    assert!(file(&r, "T-0001").ticket.is_some());
    assert_eq!(change_count(&f), before);

    // An untrusted copy reads (dry run) but doesn't write.
    let copy = f.root.parent().unwrap().join("copy");
    copy_dir(&f.root, &copy);
    std::fs::remove_dir_all(copy.join(".matyan")).unwrap();
    let mut o = OpenOptions::with_env(&copy, f.env());
    o.clock = std::sync::Arc::new(f.clock.clone());
    let mut c = Engine::open(o).unwrap();
    assert!(!c.is_trusted());
    let err = c
        .import_tasks(&ImportRequest {
            dir: copy.join("tasks"),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Untrusted);
    let r = c
        .import_tasks(&ImportRequest {
            dir: copy.join("tasks"),
            dry_run: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(file(&r, "T-0001").action, "updated");
}

#[test]
fn the_repositorys_own_tasks_import_completely() {
    let repo_tasks = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tasks");
    let f = Fixture::dir_mode();
    let dir = f.root.join("tasks");
    copy_dir(&repo_tasks, &dir);
    let files: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("T-") && n.ends_with(".md"))
        .collect();
    let mut e = f.human();
    let r = import(&mut e, &dir);
    assert!(r.invalid.is_empty(), "{:?}", r.invalid);
    assert_eq!(r.counts.created, files.len());
    // Every task is there under its alias, with its title and status.
    for name in &files {
        let text = std::fs::read_to_string(dir.join(name)).unwrap();
        let task = parse_task(&text).unwrap();
        let t = e.ticket(&task.id).unwrap();
        assert_eq!(t.ticket.title, task.title, "{name}");
        assert_eq!(
            t.ticket.status.as_deref(),
            Some(task.status.as_str()),
            "{name}"
        );
        assert_eq!(t.ticket.deps.len(), task.depends_on.len(), "{name}");
        assert_eq!(t.ticket.links, [format!("alias:{}", task.id)]);
    }
    let all = e
        .list(&ListFilter {
            all: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(all.total, files.len());
    // next returns something that can start: a todo task whose dependencies are done.
    let next = e.next(&NextQuery::default()).unwrap();
    for t in &next.tickets {
        assert_eq!(t.status.as_deref(), Some("todo"));
        assert!(t.waiting_on.is_empty());
    }
    let r = import(&mut e, &dir);
    assert_eq!(r.counts.unchanged, files.len());
    let v: Value = serde_json::to_value(&r.counts).unwrap();
    assert_eq!(v["created"], 0);
}

#[test]
fn a_file_skipped_while_planning_leaves_no_dependency_behind() {
    let f = Fixture::dir_mode();
    let dir = tasks_copy(&f, "tasks");
    // T-0001 gets a status the project doesn't have; T-0002 and T-0003 depend on it.
    let path = dir.join("T-0001-bootstrap-repo.md");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace("status: done", "status: shipped")).unwrap();
    let mut e = f.human();
    let r = e
        .import_tasks(&ImportRequest {
            dir,
            skip_invalid: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.counts.created, 3, "{r:?}");
    assert_eq!(r.counts.skipped, 1);
    assert_eq!(r.invalid[0].line, 4);
    assert!(
        r.invalid[0]
            .message
            .starts_with("status shipped is not a status")
    );
    assert!(e.ticket("T-0001").is_err());
    // The dependents were planned again without it: no dependency on a ticket that was never
    // created, and a warning instead.
    let t2 = e.ticket("T-0002").unwrap();
    assert!(t2.ticket.deps.is_empty(), "{:?}", t2.ticket.deps);
    let t3 = e.ticket("T-0003").unwrap();
    assert_eq!(t3.ticket.deps, [e.ticket("T-0002").unwrap().ticket.id]);
    assert!(
        r.warnings.contains(
            &"T-0002 depends on T-0001, which matches no file and no alias; skipped".to_string()
        ),
        "{:?}",
        r.warnings
    );
}
