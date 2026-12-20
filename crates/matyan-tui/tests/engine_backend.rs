//! The engine adapter on a real project in a temp directory (`dir:` data): the board, the
//! detail and the inbox read from the engine, and the app's conflict review and answer box
//! write through it. A second machine is simulated by dropping its change file into `ops/`,
//! as a sync would.

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use common::{enter, press};
use matyan_core::validate::encode_valid;
use matyan_core::{Actor, ActorKind, Change, ChangeId, Hlc, Op, ReplicaId, TicketId};
use matyan_engine::{
    AskRequest, ConflictFilter, CreateRequest, Engine, InitOptions, OpenOptions, UpdateRequest,
};
use matyan_store::Env;
use matyan_tui::model::{ConflictKind, Gate, SyncStatus};
use matyan_tui::{App, EngineBackend, OptionsFn, ScreenKind, UiBackend, render_ascii};
use serde_json::json;

const OTHER: &str = "zz0ther0rep";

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

    fn data_dir(&self) -> PathBuf {
        self.engine().locations().project_dir.clone()
    }

    /// Writes a change by `desk/bob` from another replica into `ops/`.
    fn drop_change(&self, hlc: Hlc, seen: BTreeMap<ReplicaId, Hlc>, ops: Vec<Op>) -> String {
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
        let (rel, bytes, record) = encode_valid(&change).unwrap();
        matyan_store::changes::write_change(&self.data_dir(), &rel, &bytes).unwrap();
        record.id.to_string()
    }
}

/// Every change file of the project, sorted.
fn change_files(p: &Project) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = matyan_store::changes::list_ops(&p.data_dir())
        .unwrap()
        .files
        .into_iter()
        .map(|f| f.path)
        .collect();
    out.sort();
    out
}

fn hlc_of(rev: &str) -> Hlc {
    rev.parse().unwrap()
}

/// A ticket with a priority conflict and a description conflict: here the priority is set to
/// 3 and a checkbox ticked; on the desk, concurrently, the priority is set to 1 and the same
/// line rewritten.
fn conflicted(p: &Project) -> String {
    let mut e = p.engine();
    let c = e
        .create(&CreateRequest {
            title: "HLC generation and clock-skew warning".into(),
            description: Some("Generate HLCs.\n- [ ] skew warning in doctor and status\n".into()),
            ..CreateRequest::default()
        })
        .unwrap();
    let id = c.ticket.id.clone();
    let created = hlc_of(c.ticket.rev.as_deref().unwrap());
    let created_change = c.write.change.clone().unwrap();
    let ours = e
        .update(&UpdateRequest {
            id: id.clone(),
            priority: Some(3),
            description: Some(matyan_engine::DescriptionEdit::Replace {
                text: "Generate HLCs.\n- [x] skew warning in doctor and status\n".into(),
                base: None,
            }),
            ..UpdateRequest::default()
        })
        .unwrap();
    let our_hlc = hlc_of(ours.write.rev.as_deref().unwrap());
    let me = e.replica_id().unwrap().clone();
    let tid = TicketId::parse(&id).unwrap();
    p.drop_change(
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
                base: Some(ChangeId::parse(&created_change).unwrap()),
                text: "Generate HLCs.\n- [ ] skew warning in doctor only\n".into(),
            },
        ],
    );
    id
}

#[test]
fn snapshot_detail_and_inbox_come_from_the_engine() {
    let p = Project::new();
    let id = conflicted(&p);
    let mut b = p.backend();
    assert_eq!(b.gate().unwrap(), Gate::Open);
    b.refresh().unwrap();
    let s = b.snapshot().unwrap();
    assert_eq!(s.project.project, "demo");
    assert_eq!(s.me, "laptop/alice");
    assert_eq!(s.status.mode, matyan_tui::model::DataMode::Dir);
    assert!(s.status.trusted && !s.status.agent_mode);
    let t = s.ticket(&id).unwrap();
    assert_eq!(t.status, "todo");
    assert_eq!(t.priority, Some(1));
    assert_eq!(t.conflicts, 2);
    assert_eq!(s.inbox.conflicts.len(), 2);

    let d = b.ticket(&id).unwrap();
    assert_eq!(d.conflicts.len(), 2);
    let field = d
        .conflicts
        .iter()
        .find(|c| c.kind == ConflictKind::Field)
        .unwrap();
    assert_eq!(field.field.as_deref(), Some("priority"));
    assert!(field.candidates[0].ours && !field.candidates[1].ours);
    assert_eq!(field.candidates[1].machine, "desk");
    assert_eq!(field.now, Some(json!(1)));
    assert_eq!(field.result, Some(1));
    let desc = d
        .conflicts
        .iter()
        .find(|c| c.kind == ConflictKind::Desc)
        .unwrap();
    let texts = desc.desc.as_ref().unwrap();
    assert_eq!(
        texts.base,
        "Generate HLCs.\n- [ ] skew warning in doctor and status\n"
    );
    assert_eq!(
        desc.candidates[0].text.as_deref(),
        Some("Generate HLCs.\n- [x] skew warning in doctor and status\n")
    );
    assert_eq!(
        desc.candidates[1].text.as_deref(),
        Some("Generate HLCs.\n- [ ] skew warning in doctor only\n")
    );
    // The fields carry their writers, for the stale-write check.
    assert_eq!(d.fields["priority"].actor, "desk/bob");
    // `create` writes the status, so its writer is known.
    assert_eq!(d.summary.status_by.as_deref(), Some("laptop/alice"));

    // The board and the review draw from it.
    let mut app = App::new(b, matyan_tui::now_ms());
    let board = render_ascii(&app, 80, 16).join("\n");
    assert!(board.contains(&format!("{id} p1 !")), "{board}");
    press(&mut app, "!");
    assert_eq!(app.screen(), ScreenKind::Review);
    let review = render_ascii(&app, 80, 14).join("\n");
    assert!(review.contains("OURS (laptop)"), "{review}");
    assert!(review.contains("THEIRS (desk)"), "{review}");
}

#[test]
fn the_conflict_review_writes_through_the_engine() {
    let p = Project::new();
    let id = conflicted(&p);
    let mut app = App::new(p.backend(), matyan_tui::now_ms());
    press(&mut app, "!");
    assert_eq!(app.current_ticket(), Some(id.as_str()));
    // Rows are sorted by conflict ID; stage ours on the priority and keep the description.
    let d = app.backend_mut().ticket(&id).unwrap();
    let prio_first = d.conflicts[0].kind == ConflictKind::Field;
    if prio_first {
        press(&mut app, "ojm");
    } else {
        press(&mut app, "mjo");
    }
    press(&mut app, "w");
    assert_eq!(app.overlay_name(), Some("save"));
    let text = render_ascii(&app, 80, 24).join("\n");
    assert!(text.contains("set priority = 3"), "{text}");
    // Ours on one conflict and keep on the other: one change (ui.md 6.4).
    assert!(text.contains("One change will be written:"), "{text}");
    let before = change_files(&p);
    enter(&mut app);
    let after = change_files(&p);
    assert_eq!(
        after.len(),
        before.len() + 1,
        "exactly one change file is written"
    );
    let new: Vec<&PathBuf> = after.iter().filter(|f| !before.contains(f)).collect();
    let change: serde_json::Value =
        serde_json::from_slice(&std::fs::read(new[0]).unwrap()).unwrap();
    let kinds: Vec<&str> = change["ops"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["t"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["set", "resolve", "resolve"], "{change}");
    // No conflicts left: the review closes.
    assert_eq!(app.screen(), ScreenKind::Board, "{:?}", app.toasts());

    let mut e = p.engine();
    let t = e.ticket(&id).unwrap();
    assert_eq!(t.ticket.priority, Some(3));
    assert_eq!(t.ticket.open_conflicts, 0);
    let all = e
        .conflicts(&ConflictFilter {
            ticket: Some(id.clone()),
            all: true,
            ..ConflictFilter::default()
        })
        .unwrap();
    let choices: Vec<String> = all
        .iter()
        .map(|c| c.resolved_by.as_ref().unwrap().choice.clone().unwrap())
        .collect();
    assert!(choices.contains(&"ours".to_string()), "{choices:?}");
    assert!(choices.contains(&"keep".to_string()), "{choices:?}");
    // The description stays merged: theirs won the overlapping hunk.
    assert_eq!(
        t.description,
        "Generate HLCs.\n- [ ] skew warning in doctor only\n"
    );
}

#[test]
fn editing_the_description_conflict_and_deleting() {
    let p = Project::new();
    let id = conflicted(&p);
    let mut app = App::new(p.backend(), matyan_tui::now_ms());
    press(&mut app, "!");
    let d = app.backend_mut().ticket(&id).unwrap();
    if d.conflicts[0].kind != ConflictKind::Desc {
        press(&mut app, "j");
    }
    press(&mut app, "e");
    let req = app.take_editor_request().expect("editor");
    assert!(
        req.text.contains("<<<<<<< a laptop/alice (ours)"),
        "{}",
        req.text
    );
    assert!(
        req.text.contains(">>>>>>> b desk/bob (theirs)"),
        "{}",
        req.text
    );
    app.finish_editor(Ok(
        "Generate HLCs.\n- [x] skew warning in doctor only\n".into()
    ));
    press(&mut app, "w");
    enter(&mut app);
    let mut e = p.engine();
    let t = e.ticket(&id).unwrap();
    assert_eq!(
        t.description,
        "Generate HLCs.\n- [x] skew warning in doctor only\n"
    );
    // The priority conflict is still open; D deletes the ticket and resolves it.
    assert_eq!(t.ticket.open_conflicts, 1);
    press(&mut app, "!");
    press(&mut app, "Dw");
    enter(&mut app);
    let t = e.ticket(&id).unwrap();
    assert!(t.ticket.deleted);
    assert_eq!(t.ticket.open_conflicts, 0);
}

#[test]
fn board_writes_and_answers_go_through_the_engine() {
    let p = Project::new();
    let mut e = p.engine();
    let c = e
        .create(&CreateRequest {
            title: "Warn on clock skew".into(),
            ..CreateRequest::default()
        })
        .unwrap();
    let id = c.ticket.id.clone();
    e.ask_human(&AskRequest {
        question: "status and doctor, or doctor only?".into(),
        options: vec!["both".into(), "doctor only".into()],
        ticket: Some(id.clone()),
        block: false,
    })
    .unwrap();
    drop(e);
    let mut app = App::new(p.backend(), matyan_tui::now_ms());
    assert_eq!(app.selected_ticket(), Some(id.as_str()));
    press(&mut app, "]p1");
    let mut e = p.engine();
    let t = e.ticket(&id).unwrap().ticket;
    assert_eq!(t.status.as_deref(), Some("in_progress"));
    assert_eq!(t.priority, Some(1));
    // The cursor followed the ticket to ACTIVE.
    assert_eq!(app.selected_ticket(), Some(id.as_str()));
    // Answer the ask from the inbox.
    press(&mut app, "i");
    enter(&mut app);
    press(&mut app, "2");
    enter(&mut app);
    let asks = e.asks(false).unwrap();
    assert_eq!(asks[0].answer.as_ref().unwrap().text, "doctor only");
    assert_eq!(asks[0].answer.as_ref().unwrap().actor, "laptop/alice");
    // A comment from the detail.
    press(&mut app, "b");
    enter(&mut app);
    press(&mut app, "c");
    press(&mut app, "Looks good.");
    app.handle_key(common::ctrl('s'));
    let t = e.ticket(&id).unwrap();
    assert_eq!(t.notes.last().unwrap().body, "Looks good.");
    // Another process's write shows after the refresh.
    e.update(&UpdateRequest {
        id: id.clone(),
        title: Some("Warn on clock skew everywhere".into()),
        ..UpdateRequest::default()
    })
    .unwrap();
    app.tick(matyan_tui::now_ms() + 2_500);
    let screen = render_ascii(&app, 80, 22).join("\n");
    assert!(screen.contains("Warn on clock skew everywhere"), "{screen}");
    // dir: data has no sync: the box says so.
    press(&mut app, "s");
    let job = app.take_sync_job().unwrap();
    let r = job.run(&|_| {}).unwrap();
    assert_eq!(r.status, SyncStatus::NotAvailable);
    app.sync_finished(Ok(r));
    let screen = render_ascii(&app, 80, 22).join("\n");
    assert!(
        screen.contains("sync: not available for dir: data"),
        "{screen}"
    );
}

#[test]
fn untrusted_and_invalid_projects_gate_the_ui() {
    let p = Project::new();
    p.engine().revoke_trust().unwrap();
    let mut b = p.backend();
    match b.gate().unwrap() {
        Gate::Untrusted(info) => {
            assert_eq!(info.project, "demo");
            assert_eq!(info.prefix, "mt");
        }
        other => panic!("{other:?}"),
    }
    let mut app = App::new(b, matyan_tui::now_ms());
    assert_eq!(app.screen(), ScreenKind::Trust);
    press(&mut app, "y");
    assert_eq!(app.screen(), ScreenKind::Board);
    assert!(p.engine().is_trusted());

    // An invalid file under ops/ keeps the project closed until it is gone.
    let month = p.data_dir().join("ops").join("2026-12");
    std::fs::create_dir_all(&month).unwrap();
    let bad = month.join("20261220T000000000Z-0-00000000000000000000000000000000.json");
    std::fs::write(&bad, "{\"hand\":\"made\"}").unwrap();
    let mut app = App::new(p.backend(), matyan_tui::now_ms());
    assert_eq!(app.screen(), ScreenKind::Invalid);
    let screen = render_ascii(&app, 77, 14).join("\n");
    assert!(
        screen.contains("ops/2026-12/20261220T000000000Z-0-"),
        "{screen}"
    );
    std::fs::remove_file(&bad).unwrap();
    press(&mut app, "r");
    assert_eq!(app.screen(), ScreenKind::Board);
}
