//! Regression tests of the part-7 review (engine reads, views, view edits, import, links,
//! diff): one test per fixed finding.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use common::{Fixture, env_for};
use matyan_core::validate::encode_valid;
use matyan_core::{Actor, ActorKind, Change, Hlc, Op, ReplicaId, TicketId};
use matyan_engine::clock::system_now_ms;
use matyan_engine::*;
use serde_json::{Value, json};

fn view_path(e: &Engine, id: &str) -> PathBuf {
    e.views_dir().join(format!("{id}.md"))
}

/// Dates a file in the past, so it isn't "too young" to be a hand edit (the 1 second rule).
fn age(path: &Path) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(5))
        .unwrap();
}

/// Writes a hand edit and dates it in the past.
fn hand_edit(path: &Path, f: impl FnOnce(String) -> String) {
    let text = std::fs::read_to_string(path).unwrap();
    std::fs::write(path, f(text)).unwrap();
    age(path);
}

fn create(e: &mut Engine, req: CreateRequest) -> String {
    e.create(&req).unwrap().ticket.id
}

fn titled(title: &str) -> CreateRequest {
    CreateRequest {
        title: title.into(),
        ..Default::default()
    }
}

fn newest_change(f: &Fixture) -> Value {
    f.change_files()
        .into_iter()
        .map(|(_, v)| v)
        .max_by_key(|v| v["hlc"].as_str().unwrap().parse::<Hlc>().unwrap())
        .unwrap()
}

/// A `dir:` project like [`Fixture::dir_mode`], with another ticket-ID prefix.
fn fixture_with_prefix(prefix: &str) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let base = matyan_store::fsutil::canonicalize(tmp.path()).unwrap();
    let home = base.join("home");
    let root = base.join("demo");
    std::fs::create_dir_all(&root).unwrap();
    let f = Fixture {
        tmp,
        home,
        root,
        clock: TestClock::new(system_now_ms()),
        machine: "laptop".into(),
    };
    let mut opts = OpenOptions::with_env(&f.root, env_for(&f.home, &f.machine, "alice"));
    opts.clock = std::sync::Arc::new(f.clock.clone());
    Engine::init(
        InitOptions {
            project: Some("demo".into()),
            prefix: Some(prefix.into()),
            data: Some("dir:.matyan-data".into()),
            dir: None,
        },
        opts,
    )
    .expect("init");
    f
}

const OTHER: &str = "zz0ther0rep";

/// Writes a change by `desk/bob` from replica `OTHER` straight into the data dir, as a pull
/// would: on disk, not yet in the index.
fn drop_change(data: &Path, hlc: Hlc, seen: BTreeMap<ReplicaId, Hlc>, ops: Vec<Op>) {
    let change = Change {
        v: 1,
        hlc,
        replica: ReplicaId::parse(OTHER).unwrap(),
        actor: Actor {
            kind: ActorKind::Human,
            name: "bob".into(),
            machine: "desk".into(),
            model: None,
            session: None,
            extra: BTreeMap::new(),
        },
        seen,
        ops,
        extra: BTreeMap::new(),
    };
    let (rel, bytes, _) = encode_valid(&change).unwrap();
    matyan_store::changes::write_change(data, &rel, &bytes).unwrap();
}

// ----- viewedit.rs ---------------------------------------------------------------------------

/// `view_rejected` warnings carry `<field> <value> not applied (<reason>)` only: the notice line
/// adds `! view_rejected <id>: ` (mcp.md 4.5), so the kind and the ticket aren't repeated.
#[test]
fn view_rejected_warnings_leave_the_kind_and_ticket_to_the_notice_line() {
    let f = Fixture::dir_mode();
    let mut alice = f.human();
    alice.config_set("human_only", json!(["done"])).unwrap();
    let id = create(&mut alice, titled("Agent edits"));
    let mut agent = f.agent("claude-code", "s1");
    hand_edit(&view_path(&agent, &id), |t| {
        t.replace("status: todo", "status: done")
    });
    agent.ticket(&id).unwrap();
    let w: Vec<Warning> = agent
        .take_warnings()
        .into_iter()
        .filter(|w| w.kind == "view_rejected")
        .collect();
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(w[0].subject.as_deref(), Some(id.as_str()));
    assert_eq!(
        w[0].message,
        "status done not applied (only a human may set it)"
    );
}

/// A stale priority is reported with its value, not as Rust's `Some(0)`.
#[test]
fn a_stale_priority_is_reported_with_its_value() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(&mut e, titled("Priorities"));
    let mut opts = f.options(None);
    opts.views = false;
    let mut other = Engine::open(opts).unwrap();
    other
        .update(&UpdateRequest {
            id: id.clone(),
            priority: Some(1),
            ..Default::default()
        })
        .unwrap();
    hand_edit(&view_path(&e, &id), |t| {
        t.replace("priority: 2", "priority: 0")
    });
    e.ticket(&id).unwrap();
    let rej: Vec<String> = e
        .take_view_reports()
        .iter()
        .filter(|r| r.kind == ViewReportKind::Rejected)
        .map(|r| r.message())
        .collect();
    assert_eq!(
        rej,
        [format!(
            "view_rejected {id}: priority 0 not applied (it also changed since the view was \
             generated)"
        )]
    );
    assert_eq!(e.ticket(&id).unwrap().ticket.priority, Some(1));
}

/// An editor buffer opened before the view was regenerated and saved over it later holds the
/// older generation: only what the human edited is written. What changed in between (title,
/// a label, a description line) is neither reverted nor removed.
#[test]
fn an_editor_buffer_older_than_the_view_reverts_nothing() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(
        &mut e,
        CreateRequest {
            title: "Original".into(),
            labels: vec!["core".into()],
            description: Some("alpha\nbeta\ngamma\n".into()),
            ..Default::default()
        },
    );
    let path = view_path(&e, &id);
    let opened = std::fs::read_to_string(&path).unwrap();

    // While the editor is open, an agent changes the ticket; the view is regenerated.
    let mut agent = f.agent("claude-code", "s1");
    agent
        .update(&UpdateRequest {
            id: id.clone(),
            title: Some("Renamed".into()),
            labels: vec![SetEdit::Add("ux".into())],
            description: Some(DescriptionEdit::Replace {
                text: "ALPHA\nbeta\ngamma\n".into(),
                base: None,
            }),
            ..Default::default()
        })
        .unwrap();
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("title: Renamed")
    );

    // The human saves the old buffer with their own edits: priority and the last line.
    std::fs::write(
        &path,
        opened
            .replace("priority: 2", "priority: 0")
            .replace("gamma\n", "GAMMA\n"),
    )
    .unwrap();
    age(&path);
    let t = e.ticket(&id).unwrap();
    assert_eq!(t.ticket.title, "Renamed");
    assert_eq!(t.ticket.labels, ["core", "ux"]);
    assert_eq!(t.ticket.priority, Some(0));
    assert_eq!(t.description, "ALPHA\nbeta\nGAMMA\n");
    let reports = e.take_view_reports();
    assert!(
        reports.iter().all(|r| r.kind == ViewReportKind::Ingested),
        "{reports:?}"
    );
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("title: Renamed\n"), "{text}");
}

/// An editor buffer saved again after its first save was ingested (and the view regenerated)
/// is an older generation too: its earlier edit, already in the ticket, is not reported stale.
#[test]
fn a_buffer_saved_again_after_its_edit_was_ingested_is_quiet() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(&mut e, titled("Original"));
    let path = view_path(&e, &id);
    let buffer = std::fs::read_to_string(&path)
        .unwrap()
        .replace("title: Original", "title: Mine");
    std::fs::write(&path, &buffer).unwrap();
    age(&path);
    assert_eq!(e.ticket(&id).unwrap().ticket.title, "Mine");
    assert!(
        e.take_view_reports()
            .iter()
            .all(|r| r.kind == ViewReportKind::Ingested)
    );

    // The same buffer, one more edit, saved over the regenerated view.
    std::fs::write(&path, buffer.replace("priority: 2", "priority: 0")).unwrap();
    age(&path);
    let t = e.ticket(&id).unwrap();
    assert_eq!(
        (t.ticket.title.as_str(), t.ticket.priority),
        ("Mine", Some(0))
    );
    let reports = e.take_view_reports();
    assert!(
        reports.iter().all(|r| r.kind == ViewReportKind::Ingested),
        "{reports:?}"
    );
}

/// The stale-view rule compares with the state after a refresh: a change that reached the data
/// dir since (a pull) is not overwritten by the hand-edited field.
#[test]
fn a_view_edit_does_not_overwrite_a_change_that_arrived_on_disk() {
    let f = Fixture::dir_mode();
    let data = f.data_dir();
    let mut e = f.human();
    let c = e.create(&titled("Original")).unwrap();
    let id = c.ticket.id.clone();
    let created: Hlc = c.ticket.rev.as_deref().unwrap().parse().unwrap();
    let me = e.replica_id().unwrap().clone();
    drop_change(
        &data,
        Hlc::new(created.wall_ms + 10, 0),
        BTreeMap::from([(me, created)]),
        vec![Op::Set {
            ticket: TicketId::parse(&id).unwrap(),
            field: "title".into(),
            value: json!("Teammate's title"),
        }],
    );
    hand_edit(&view_path(&e, &id), |t| {
        t.replace("title: Original", "title: Mine")
    });
    let t = e.ticket(&id).unwrap();
    assert_eq!(t.ticket.title, "Teammate's title");
    let reports = e.take_view_reports();
    assert!(
        reports
            .iter()
            .any(|r| r.kind == ViewReportKind::Rejected && r.field.as_deref() == Some("title")),
        "{reports:?}"
    );
}

// ----- views.rs ------------------------------------------------------------------------------

/// A description stored with CRLF line ends is not rewritten by an unrelated view edit
/// (`views::parse` reads the view's CRLF as LF).
#[test]
fn a_crlf_description_is_not_rewritten_by_an_unrelated_view_edit() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(
        &mut e,
        CreateRequest {
            title: "Windows text".into(),
            description: Some("one\r\ntwo\r\n".into()),
            ..Default::default()
        },
    );
    hand_edit(&view_path(&e, &id), |t| {
        t.replace("title: Windows text", "title: Renamed")
    });
    let t = e.ticket(&id).unwrap();
    assert_eq!(t.ticket.title, "Renamed");
    assert_eq!(t.description, "one\r\ntwo\r\n");
    let ops: Vec<String> = newest_change(&f)["ops"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["t"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ops, ["set"]);
}

/// A view saved with a UTF-8 byte-order mark (some editors add one) is ingested.
#[test]
fn a_view_saved_with_a_byte_order_mark_is_ingested() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(&mut e, titled("Notepad"));
    hand_edit(&view_path(&e, &id), |t| {
        format!(
            "\u{feff}{}",
            t.replace("title: Notepad", "title: Saved by Notepad")
        )
    });
    assert_eq!(e.ticket(&id).unwrap().ticket.title, "Saved by Notepad");
    assert!(
        !e.take_warnings().iter().any(|w| w.kind == "view"),
        "no parse warning"
    );
}

/// A long-lived process (MCP server, TUI) regenerates a deleted view on its next operation,
/// a read too, although the index `seq` didn't move.
#[test]
fn a_deleted_view_is_regenerated_by_a_read() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(&mut e, titled("Delete my view"));
    let path = view_path(&e, &id);
    std::fs::remove_file(&path).unwrap();
    e.list(&ListFilter::default()).unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().starts_with("---\n"));
    let index = e.views_dir().join("INDEX.md");
    std::fs::remove_file(&index).unwrap();
    e.list(&ListFilter::default()).unwrap();
    assert!(index.exists());
}

/// A regeneration that fails half way leaves no view that matches neither recorded hash: the
/// records are saved (new hash, and the hash on disk as the previous one) before any view is
/// replaced (runtime.md 15, atomicity).
#[test]
fn a_regeneration_that_fails_half_way_leaves_no_fake_hand_edit() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let mut ids: Vec<String> = ["First", "Second"]
        .iter()
        .map(|t| create(&mut e, titled(t)))
        .collect();
    ids.sort();
    let (first, last) = (ids[0].clone(), ids[1].clone());
    let changes = f.change_files().len();

    // Another process changes both titles without regenerating the views.
    let mut opts = f.options(None);
    opts.views = false;
    let mut quiet = Engine::open(opts).unwrap();
    for id in &ids {
        quiet
            .update(&UpdateRequest {
                id: id.clone(),
                title: Some(format!("{id} renamed")),
                ..Default::default()
            })
            .unwrap();
    }

    // The next regeneration writes `first`, then fails on `last` (IDs in order).
    let blocker = e.views_dir().join(format!(".{last}.md.tmp"));
    std::fs::create_dir(&blocker).unwrap();
    e.list(&ListFilter::default()).unwrap();
    let w = e.take_warnings();
    assert!(w.iter().any(|w| w.kind == "views"), "{w:?}");
    std::fs::remove_dir(&blocker).unwrap();

    // Once the views are old enough to count as edits, nothing is ingested and both views
    // are current.
    for id in &ids {
        age(&view_path(&e, id));
    }
    e.list(&ListFilter::default()).unwrap();
    let w = e.take_warnings();
    assert!(!w.iter().any(|w| w.kind == "view_rejected"), "{w:?}");
    assert!(e.take_view_reports().is_empty());
    assert_eq!(f.change_files().len(), changes + 2);
    for id in [&first, &last] {
        let text = std::fs::read_to_string(view_path(&e, id)).unwrap();
        assert!(text.contains(&format!("title: {id} renamed")), "{text}");
    }
}

// ----- read.rs -------------------------------------------------------------------------------

/// The hidden counts of `list` are what `--all` would add to this list: they follow the other
/// filters.
#[test]
fn hidden_counts_follow_the_other_filters() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    for t in ["Done one", "Done two"] {
        let id = create(&mut e, titled(t));
        e.update(&UpdateRequest {
            id,
            status: Some("done".into()),
            ..Default::default()
        })
        .unwrap();
    }
    create(
        &mut e,
        CreateRequest {
            title: "Core work".into(),
            labels: vec!["core".into()],
            ..Default::default()
        },
    );
    let all = e.list(&ListFilter::default()).unwrap();
    assert_eq!((all.total, all.hidden.done), (1, 2));
    let core = e
        .list(&ListFilter {
            labels: vec!["core".into()],
            ..Default::default()
        })
        .unwrap();
    assert_eq!((core.total, core.hidden.done), (1, 0));
    let core_all = e
        .list(&ListFilter {
            labels: vec!["core".into()],
            all: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(core_all.total, 1, "--all adds nothing, as the count said");
}

/// A project prefix may be `cf` or `q` (`^[a-z][a-z0-9]{0,7}$`): its ticket IDs still resolve
/// as tickets. Conflict IDs resolve in any case.
#[test]
fn tickets_resolve_when_the_prefix_looks_like_a_conflict_or_ask_id() {
    for prefix in ["cf", "q"] {
        let f = fixture_with_prefix(prefix);
        let mut e = f.human();
        let id = create(&mut e, titled("Prefix"));
        assert!(id.starts_with(&format!("{prefix}-")), "{id}");
        match e.get(&id).unwrap() {
            GetResult::Ticket(t) => assert_eq!(t.ticket.id, id),
            other => panic!("{prefix}: {other:?}"),
        }
        assert_eq!(e.resolve_ticket(&id).unwrap().as_str(), id);
        // An unknown one is not found, not "not a conflict ID".
        let err = e.get(&format!("{prefix}-zzzzz")).unwrap_err();
        assert_eq!(err.code, ErrorCode::NotFound, "{err:?}");
    }
    let f = Fixture::dir_mode();
    let mut e = f.human();
    match e.resolve("CF-3A9C1E0B2D4F").unwrap() {
        Target::Conflict(c) => assert_eq!(c, "cf-3a9c1e0b2d4f"),
        other => panic!("{other:?}"),
    }
    assert!(e.resolve("cf-xyz").is_err());
}

/// `resume` in full detail doesn't cut the asks (mcp.md 5.10); compact shows at most 5.
#[test]
fn resume_in_full_detail_shows_every_ask() {
    let f = Fixture::dir_mode();
    let mut agent = f.agent("claude-code", "s1");
    for i in 0..7 {
        agent
            .ask_human(&AskRequest {
                question: format!("Question {i}?"),
                ..Default::default()
            })
            .unwrap();
    }
    let compact = agent.resume(&ResumeQuery::default()).unwrap();
    assert_eq!(compact.asks.len(), 5);
    let full = agent
        .resume(&ResumeQuery {
            full: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(full.asks.len(), 7);
}

// ----- import.rs -----------------------------------------------------------------------------

/// A skipped file named `T-0007.md` (no slug) keeps its task ID as its alias.
#[test]
fn a_skipped_file_without_a_slug_keeps_its_alias() {
    let f = Fixture::dir_mode();
    let dir = f.root.join("tasks");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("T-0007.md"), "not a task file\n").unwrap();
    let mut e = f.human();
    let r = e
        .import_tasks(&ImportRequest {
            dir: dir.clone(),
            skip_invalid: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r.files.len(), 1, "{r:?}");
    assert_eq!(r.files[0].action, "skipped");
    assert_eq!(r.files[0].alias.as_deref(), Some("T-0007"));
}
