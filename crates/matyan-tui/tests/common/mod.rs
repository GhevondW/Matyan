//! Fixtures shared by the TUI tests: the project of the ui.md mockups, keys, and the mockups
//! themselves, read from `docs/spec/ui.md`.
#![allow(dead_code)]

use std::collections::BTreeMap;

use matyan_core::Hlc;
use matyan_core::hlc::DateTime;
use matyan_core::query::{Category, Settings};
use matyan_tui::App;
use matyan_tui::fake::FakeBackend;
use matyan_tui::model::{
    AskInfo, CandidateInfo, ClaimInfo, ConflictInfo, ConflictKind, DepInfo, DescTexts, FieldInfo,
    NoteInfo, TicketDetail, TicketSummary,
};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::{Value, json};

pub const UI_MD: &str = include_str!("../../../../docs/spec/ui.md");

/// The `n`-th ```text block of ui.md (1-based), as lines.
pub fn mockup(n: usize) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut cur: Option<Vec<String>> = None;
    for line in UI_MD.lines() {
        match (&mut cur, line) {
            (None, "```text") => cur = Some(Vec::new()),
            (Some(_), "```") => blocks.push(cur.take().unwrap()),
            (Some(b), l) => b.push(l.trim_end().to_string()),
            (None, _) => {}
        }
    }
    blocks[n - 1].clone()
}

/// Cuts a rectangle out of rendered lines.
pub fn crop(lines: &[String], x: usize, y: usize, w: usize, h: usize) -> Vec<String> {
    lines[y..y + h]
        .iter()
        .map(|l| {
            let chars: Vec<char> = l.chars().collect();
            let end = (x + w).min(chars.len());
            let s: String = if x < chars.len() {
                chars[x..end].iter().collect()
            } else {
                String::new()
            };
            s.trim_end().to_string()
        })
        .collect()
}

/// Asserts line by line, with a readable diff.
pub fn assert_lines(actual: &[String], expected: &[String]) {
    if actual != expected {
        let mut msg = String::from("\nrendered vs expected:\n");
        for i in 0..actual.len().max(expected.len()) {
            let a = actual.get(i).map_or("<none>", String::as_str);
            let e = expected.get(i).map_or("<none>", String::as_str);
            let mark = if a == e { ' ' } else { '!' };
            msg.push_str(&format!("{mark} got |{a}|\n{mark} exp |{e}|\n"));
        }
        panic!("{msg}");
    }
}

pub fn ms(month: u32, day: u32, hour: u32, minute: u32) -> u64 {
    DateTime {
        year: 2026,
        month,
        day,
        hour,
        minute,
        second: 0,
        millis: 0,
    }
    .to_ms()
    .unwrap()
}

pub fn hlc(month: u32, day: u32, hour: u32, minute: u32) -> Hlc {
    Hlc::new(ms(month, day, hour, minute), 0)
}

/// 2026-12-20 09:50 UTC, the clock of the mockups.
pub fn now() -> u64 {
    ms(12, 20, 9, 50)
}

pub fn key(c: char) -> KeyEvent {
    let m = if c.is_ascii_uppercase() || "!?{}<>~".contains(c) {
        KeyModifiers::SHIFT
    } else {
        KeyModifiers::NONE
    };
    KeyEvent::new(KeyCode::Char(c), m)
}

pub fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

pub fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

/// Presses each character as a key.
pub fn press<B: matyan_tui::UiBackend>(app: &mut App<B>, keys: &str) {
    for c in keys.chars() {
        app.handle_key(key(c));
    }
}

pub fn enter<B: matyan_tui::UiBackend>(app: &mut App<B>) {
    app.handle_key(code(KeyCode::Enter));
}

pub fn esc<B: matyan_tui::UiBackend>(app: &mut App<B>) {
    app.handle_key(code(KeyCode::Esc));
}

pub const LAPTOP_AGENT: &str = "laptop/claude-code#k3m9x2tw";
pub const DESK: &str = "desk/ghevond";
pub const ME: &str = "laptop/ghevond";

fn field(v: Value, actor: &str, h: Hlc) -> FieldInfo {
    FieldInfo {
        value: v,
        actor: actor.into(),
        hlc: h,
    }
}

/// A ticket with its fields set by `actor` at `h`.
pub fn ticket(id: &str, title: &str, status: &str, prio: Option<u8>) -> TicketDetail {
    let s = Settings::default();
    let h = hlc(12, 19, 20, 0);
    let mut fields = BTreeMap::new();
    fields.insert("title".into(), field(json!(title), DESK, h));
    fields.insert("status".into(), field(json!(status), DESK, h));
    if let Some(p) = prio {
        fields.insert("priority".into(), field(json!(p), DESK, h));
    }
    TicketDetail {
        summary: TicketSummary {
            id: id.into(),
            title: title.into(),
            status: status.into(),
            category: s.category(status),
            priority: prio,
            updated: Some(h),
            updated_by: Some(DESK.into()),
            status_by: Some(DESK.into()),
            ..TicketSummary::default()
        },
        fields,
        ..TicketDetail::default()
    }
}

pub fn candidate(actor: &str, ours: bool, h: Hlc) -> CandidateInfo {
    CandidateInfo {
        op: format!("{:032x}/0", h.wall_ms),
        hlc: h,
        actor: actor.into(),
        machine: actor.split('/').next().unwrap().into(),
        ours,
        ..CandidateInfo::default()
    }
}

/// The status conflict of mt-9a1cd (ui.md sections 6.2 and 7).
pub fn status_conflict() -> ConflictInfo {
    let mut a = candidate(LAPTOP_AGENT, true, hlc(12, 20, 8, 50));
    a.value = Some(json!("in_progress"));
    let mut b = candidate(DESK, false, hlc(12, 20, 8, 52));
    b.value = Some(json!("review"));
    ConflictInfo {
        id: "cf-0d4e7a11b9c3".into(),
        kind: ConflictKind::Field,
        ticket: "mt-9a1cd".into(),
        field: Some("status".into()),
        candidates: vec![a, b],
        result: Some(1),
        now: Some(json!("review")),
        ..ConflictInfo::default()
    }
}

pub const DESC_BASE: &str = "Generate HLCs as in format.md section 5, under the write lock.\n\
- [ ] generation under the lock\n- [ ] skew warning in doctor and status\n";
pub const DESC_OURS: &str = "Generate HLCs as in format.md section 5, under the write lock.\n\
- [ ] generation under the lock\n- [x] skew warning in doctor and status\n";
pub const DESC_THEIRS: &str = "Generate HLCs as in format.md section 5, under the write lock.\n\
- [ ] generation under the lock\n- [ ] skew warning in doctor only\n";

/// The description conflict of mt-9a1cd (ui.md section 6.3).
pub fn desc_conflict() -> ConflictInfo {
    let mut a = candidate(LAPTOP_AGENT, true, hlc(12, 20, 8, 50));
    a.text = Some(DESC_OURS.into());
    let mut b = candidate(DESK, false, hlc(12, 20, 8, 52));
    b.text = Some(DESC_THEIRS.into());
    ConflictInfo {
        id: "cf-81d0c4a9e2b7".into(),
        kind: ConflictKind::Desc,
        ticket: "mt-9a1cd".into(),
        candidates: vec![a, b],
        result: Some(1),
        desc: Some(DescTexts {
            base: DESC_BASE.into(),
            now: DESC_THEIRS.into(),
        }),
        ..ConflictInfo::default()
    }
}

/// The priority conflict of mt-k3m9x (ui.md section 7).
pub fn priority_conflict() -> ConflictInfo {
    let mut a = candidate(LAPTOP_AGENT, true, hlc(12, 20, 8, 40));
    a.value = Some(json!(3));
    let mut b = candidate(DESK, false, hlc(12, 20, 8, 45));
    b.value = Some(json!(1));
    ConflictInfo {
        id: "cf-3a9c1e0b2d4f".into(),
        kind: ConflictKind::Field,
        ticket: "mt-k3m9x".into(),
        field: Some("priority".into()),
        candidates: vec![a, b],
        result: Some(1),
        now: Some(json!(1)),
        ..ConflictInfo::default()
    }
}

pub const ASK_ID: &str = "3f9a0c2e5b6d7e8f9a0b1c2d3e4f5a6b/0";

pub fn ask() -> AskInfo {
    AskInfo {
        id: ASK_ID.into(),
        hlc: hlc(12, 20, 9, 12),
        actor: LAPTOP_AGENT.into(),
        question: "Should matyan status warn about clock skew, or only matyan doctor?".into(),
        options: vec!["status and doctor".into(), "doctor only".into()],
        ticket: Some("mt-4hx2p".into()),
        answer: None,
    }
}

fn note(h: Hlc, actor: &str, kind: &str, body: &str) -> NoteInfo {
    NoteInfo {
        id: format!("{:032x}/0", h.wall_ms),
        hlc: h,
        actor: actor.into(),
        kind: kind.into(),
        body: body.into(),
    }
}

/// mt-9a1cd as the detail mockup shows it (ui.md section 5).
pub fn hlc_ticket() -> TicketDetail {
    let mut t = ticket(
        "mt-9a1cd",
        "HLC generation and clock-skew warning",
        "review",
        Some(0),
    );
    t.fields.insert(
        "type".into(),
        field(json!("task"), DESK, hlc(12, 19, 20, 0)),
    );
    t.fields.get_mut("status").unwrap().actor = LAPTOP_AGENT.into();
    t.summary.ticket_type = Some("task".into());
    t.summary.labels = vec!["core".into(), "m1".into()];
    t.summary.updated = Some(hlc(12, 20, 9, 41));
    t.summary.updated_by = Some(LAPTOP_AGENT.into());
    t.summary.status_by = Some(LAPTOP_AGENT.into());
    t.claim = Some(ClaimInfo {
        holder: LAPTOP_AGENT.into(),
        lease_ends_ms: now() + 29 * 60_000 + 30_000,
    });
    t.deps = vec![DepInfo {
        id: "mt-2b8xq".into(),
        status: Some("done".into()),
    }];
    t.links = vec!["discovered_from:mt-7f3k9".into()];
    t.description = "Generate HLCs as in format.md section 5, under the project write lock.\n\
Warn when a change's wall time is more than 10 minutes ahead.\n\
- [ ] generation under the write lock\n\
- [ ] skew warning in doctor and status"
        .into();
    t.description_head = Some("5863fa6b85651ef0daf64a4be6c1df6e".into());
    t.notes = vec![
        note(
            hlc(12, 19, 22, 10),
            "laptop/claude-code#p7d2qa5e",
            "worklog",
            "Started on the Hlc type.",
        ),
        note(
            hlc(12, 19, 23, 50),
            "laptop/claude-code#p7d2qa5e",
            "handoff",
            "Done: Hlc type, parse and format, ordering tests.",
        ),
        note(
            hlc(12, 20, 8, 47),
            DESK,
            "comment",
            "Wait for the index schema first.",
        ),
    ];
    t.conflicts = vec![status_conflict(), desc_conflict()];
    t
}

/// The project of the mockups: the board of ui.md section 4, with the inbox of section 7.
pub fn project() -> FakeBackend {
    let mut b = FakeBackend {
        me: ME.into(),
        ..FakeBackend::default()
    };
    b.status.pending = 4;
    b.status.ahead = Some(1);
    b.status.behind = Some(3);
    b.status.last_fetch_ms = Some(now() - 12 * 60_000);
    let claim = |t: &mut TicketDetail, who: &str| {
        t.claim = Some(ClaimInfo {
            holder: who.into(),
            lease_ends_ms: now() + 20 * 60_000,
        })
    };
    let mut k3 = ticket(
        "mt-k3m9x",
        "Merge3 test vectors from format.md 8.5",
        "todo",
        Some(1),
    );
    k3.conflicts = vec![priority_conflict()];
    let v7 = ticket("mt-v7c2d", "CLI list and show", "todo", Some(2));
    let mut q8 = ticket("mt-q8w3e", "Import tasks", "todo", Some(3));
    q8.summary.waiting = true;
    let mut f7 = ticket(
        "mt-7f3k9",
        "Fold engine with conflicts",
        "in_progress",
        Some(1),
    );
    claim(&mut f7, "laptop/claude-code#p7d2qa5e");
    let mut p0 = ticket("mt-p0qrs", "View writer", "in_progress", Some(2));
    claim(&mut p0, "desk/claude-code#aa11bb22");
    let h4 = ticket("mt-4hx2p", "Warn on clock skew", "blocked", Some(3));
    let hl = hlc_ticket();
    let b8 = ticket(
        "mt-2b8xq",
        "Index schema and merge bookkeeping",
        "review",
        Some(1),
    );
    b.tickets = vec![k3, v7, q8, f7, p0, h4, hl, b8];
    for i in 1..=9 {
        b.tickets.push(ticket(
            &format!("mt-d{i:04}"),
            &format!("Finished work {i}"),
            "done",
            Some(2),
        ));
    }
    b.asks = vec![ask()];
    b
}

/// The default statuses with `done` human-only (the move menu of ui.md section 4).
pub fn human_only_done(b: &mut FakeBackend) {
    b.settings.human_only = vec!["done".into()];
}

pub fn app(b: FakeBackend) -> App<FakeBackend> {
    App::new(b, now())
}

pub fn summary_of<'a>(b: &'a FakeBackend, id: &str) -> &'a TicketSummary {
    &b.tickets
        .iter()
        .find(|t| t.summary.id == id)
        .unwrap()
        .summary
}

pub fn category_of(b: &FakeBackend, id: &str) -> Category {
    summary_of(b, id).category
}
