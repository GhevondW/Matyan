//! Token budgets (mcp.md section 9): tokens are characters / 4, rounded up.
//!
//! - Every example of mcp.md, as the server renders it, against its budget.
//! - The tool definitions as the real server sends them (`tools/list` result plus the
//!   `instructions` of `initialize`) against 2,500 tokens.
//! - Typical and capped compact responses built from worst-case data against the caps.
//!
//! Run with `--nocapture` to see the table of measured sizes.

mod common;

use std::fmt::Write as _;

use common::example_project::{self as ex, ME};
use common::project::Project;
use common::render::render;
use common::spec::{self, tokens};
use common::to_engine as te;
use common::view::*;
use matyan_engine::ActorEnv;
use matyan_engine::compact::{self, View};
use matyan_engine::read::GetResult;
use matyan_mcp::backend::{NextReply, SyncReport};
use matyan_mcp::format::{self, Reply};
use serde_json::json;

/// Examples whose rendering differs from the spec (see `examples.rs`); their budget is still
/// checked, their stated size is not.
const KNOWN_COMPACT_DEVIATIONS: &[&str] = &["get_conflict"];

// --------------------------------------------------------------- examples

#[test]
fn every_example_is_within_its_budget() {
    let rows = spec::budgets();
    let mut table = String::from("\nexample        tokens  budget\n");
    let mut over = Vec::new();
    for e in spec::examples() {
        let row = &rows[spec::budget_label(&e.name)];
        let measured = tokens(&render(&e.name));
        let budget = if e.name == "resume" {
            // "450 + context": the context is extra.
            row.budget + ex::CONTEXT.chars().count().div_ceil(4)
        } else if e.name == "notices" {
            // "30 per notice".
            row.budget * ex::notices().len()
        } else {
            row.budget
        };
        writeln!(table, "{:<14} {measured:>6}  {budget:>6}", e.name).unwrap();
        if !KNOWN_COMPACT_DEVIATIONS.contains(&e.name.as_str()) {
            assert_eq!(
                measured, e.tokens,
                "{}: the spec states ~{} tokens",
                e.name, e.tokens
            );
        }
        if measured > budget {
            over.push(format!("{}: {measured} > {budget}", e.name));
        }
    }
    println!("{table}");
    assert!(over.is_empty(), "over budget: {over:?}");
}

// ------------------------------------------------------- tool definitions

#[tokio::test]
async fn tool_definitions_fit_in_2500_tokens() {
    let p = Project::dir_mode();
    let mut client =
        common::client::Client::start(p.backend(ActorEnv::default()), Default::default());
    let init = client.initialize("claude-code").await;
    let instructions = init["result"]["instructions"].as_str().unwrap().to_string();
    let list = client.request("tools/list", json!({})).await;
    let result = serde_json::to_string(&list["result"]).unwrap();
    client.close().await.unwrap();

    let list_chars = result.chars().count();
    let instr_chars = instructions.chars().count();
    let total = (list_chars + instr_chars).div_ceil(4);
    let mut table = format!(
        "\ntools/list result {list_chars} chars + instructions {instr_chars} chars = {} chars, ~{total} tokens (budget 2500)\n",
        list_chars + instr_chars
    );
    for t in list["result"]["tools"].as_array().unwrap() {
        let s = serde_json::to_string(t).unwrap();
        writeln!(
            table,
            "  {:<10} {:>5} chars",
            t["name"].as_str().unwrap(),
            s.chars().count()
        )
        .unwrap();
    }
    println!("{table}");
    assert!(
        total <= 2500,
        "tool definitions are ~{total} tokens; the budget is 2,500"
    );
}

// ------------------------------------------------- worst-case fixtures

/// An 80-character title.
const TITLE: &str =
    "Implement the frobnicator for the widget pipeline and add the regression tests ok";

fn id(i: usize) -> String {
    let alphabet = b"0123456789abcdefghjkmnpqrstvwxyz";
    let a = alphabet[i % 32] as char;
    let b = alphabet[(i / 32) % 32] as char;
    format!("mt-q{b}{a}7w")
}

/// A 30-character actor ID that isn't this agent.
fn actor(i: usize) -> String {
    let a = format!("workstation/codex-agent#s{i:05}");
    assert_eq!(a.chars().count(), 30);
    a
}

fn long_text(chars: usize, line: usize) -> String {
    let mut s = String::new();
    let mut col = 0;
    while s.chars().count() < chars {
        if col == line {
            s.push('\n');
            col = 0;
        } else {
            s.push(if col % 6 == 5 { ' ' } else { 'x' });
            col += 1;
        }
    }
    s
}

/// A ticket with every flag a list can show: held by a 30-char actor, a conflict, an ask.
fn ticket(i: usize, held: Option<String>) -> Ticket {
    Ticket {
        id: id(i),
        status: "in_progress".into(),
        priority: Some(2),
        title: TITLE.into(),
        held_by: held.clone(),
        conflicts: 2,
        asks: 1,
        ticket_type: Some("task".into()),
        labels: vec!["core".into(), "m1".into(), "cli".into()],
        deps: vec![
            Dep {
                id: id(900),
                status: "done".into(),
            },
            Dep {
                id: id(901),
                status: "done".into(),
            },
        ],
        links: vec![format!("discovered_from:{}", id(902))],
        lease: held.map(|_| Lease::Left(1799)),
        rev: "2026-12-20T08:41:02.117Z/12".into(),
        by: actor(1),
        ..Default::default()
    }
}

/// A field conflict with 4 candidates (3 shown, then `+1 more`), values cut at 60 chars.
fn conflict(i: usize) -> Conflict {
    let cand = |j: usize| Candidate {
        ours: j == 0,
        value: Some(json!("v".repeat(70))),
        deletes: false,
        actor: actor(10 + j),
        time_ms: ex::now(),
    };
    Conflict {
        id: format!("cf-{i:012x}"),
        ticket: id(0),
        kind: ConflictKind::Field {
            field: "priority".into(),
        },
        candidates: (0..4).map(cand).collect(),
        standing: Some(1),
        resolved_by: None,
    }
}

/// An ask with its question and answer at the 300-char cut and two short options.
fn ask(i: usize, answered: bool) -> Ask {
    Ask {
        id: format!("{:08x}00112233445566778899aabbcc/{}", i, i % 3),
        ticket: Some(id(0)),
        actor: actor(20),
        time_ms: ex::now(),
        question: long_text(400, 1000),
        options: vec!["x".repeat(30), "y".repeat(30)],
        answer: answered.then(|| Answer {
            actor: actor(21),
            time_ms: ex::now(),
            text: long_text(400, 1000),
        }),
    }
}

fn note(kind: &str, chars: usize) -> Note {
    Note {
        kind: kind.into(),
        actor: actor(30),
        time_ms: ex::now(),
        body: long_text(chars, 72),
    }
}

/// A G-block at every compact limit: 6 conflicts (5 shown), 4 open asks (3 shown), a 3,000-char
/// description (cut at 2,000), 5 notes (a handoff and a newer note shown, cut at 600).
fn detail(held: Option<String>) -> TicketDetail {
    TicketDetail {
        ticket: ticket(0, held),
        conflicts: (0..6).map(conflict).collect(),
        asks: (0..4).map(|i| ask(i, false)).collect(),
        description: long_text(3000, 72),
        desc_head: None,
        notes: vec![
            note("comment", 700),
            note("handoff", 700),
            note("revision", 700),
            note("comment", 700),
            note("worklog", 700),
        ],
        created: None,
        claim_since: None,
    }
}

/// The same G-block without conflicts and asks: what `next {claim:true}` usually shows.
fn detail_plain(held: Option<String>) -> TicketDetail {
    TicketDetail {
        conflicts: vec![],
        asks: vec![],
        ..detail(held)
    }
}

fn claim_out(i: usize) -> ClaimOut {
    ClaimOut {
        ticket: id(i),
        kind: ClaimKind::TookOver {
            from: "laptop/claude-code#p7d2qa5e".into(),
        },
        status: Some(("todo".into(), "in_progress".into())),
        lease_s: 86_399,
        local_until_sync: true,
    }
}

fn view() -> View {
    View::new(ME, ex::now())
}

fn body(r: Reply) -> String {
    format::body(&view(), &r).0
}

fn error(e: ErrorOut) -> String {
    format::error(&view(), &te::error(&e, ex::now())).0
}

/// The measured worst cases, by the label of the budget table.
fn measured() -> Vec<(&'static str, String)> {
    let now = ex::now();
    let mut v: Vec<(&'static str, String)> = Vec::new();
    // Ready work: status todo, held by nobody else (here: this session).
    let ready: Vec<Ticket> = (0..20)
        .map(|i| Ticket {
            status: "todo".into(),
            ..ticket(i, Some(ME.into()))
        })
        .collect();
    let next = NextOut {
        you_hold: (0..3).map(id).collect(),
        ready: 999,
        tickets: ready,
        claimed: None,
    };
    v.push((
        "`next` (list of 3)",
        body(Reply::Next(NextReply::List(te::next(&next, now)))),
    ));
    let next_claim = NextOut {
        you_hold: (1..3).map(id).collect(),
        ready: 999,
        tickets: vec![],
        claimed: Some(NextClaimed {
            claim: claim_out(0),
            more_ready: 998,
            detail: detail_plain(Some(ME.into())),
        }),
    };
    v.push((
        "`next` with `claim`",
        body(Reply::Next(NextReply::Claimed(Box::new(te::next_claim(
            &next_claim,
            now,
        ))))),
    ));
    v.push((
        "`get` (ticket)",
        body(Reply::Get(GetResult::Ticket(Box::new(te::detail(
            &detail(Some(actor(2))),
            now,
        ))))),
    ));
    v.push((
        "`get` (conflict)",
        body(Reply::Get(GetResult::Conflict(Box::new(te::conflict(
            &conflict(1),
        ))))),
    ));
    let search = SearchOut {
        query: Some("frobnicator widget".into()),
        total: 999,
        offset: 0,
        tickets: (0..100).map(|i| ticket(i, Some(actor(3)))).collect(),
    };
    v.push((
        "`search` (3 results)",
        body(Reply::Search(
            te::search(&search, now),
            search.query.clone(),
            0,
        )),
    ));
    v.push(("`claim`", body(Reply::Claim(te::claim(&claim_out(0), now)))));
    let release = ReleaseOut {
        ticket: id(0),
        status: StatusOutcome::Changed {
            old: "in_progress".into(),
            new: "todo".into(),
        },
    };
    v.push((
        "`release`",
        body(Reply::Release(te::release(&release, now))),
    ));
    let create = CreateOut {
        ticket: ticket(0, Some(ME.into())),
        claimed_lease_s: Some(86_399),
    };
    v.push(("`create`", body(Reply::Create(te::create(&create, now)))));
    let update = UpdateOut {
        ticket: id(0),
        items: vec![
            ChangeItem::Field {
                name: "status".into(),
                old: Some(json!("in_progress")),
                new: Some(json!("review")),
            },
            ChangeItem::Field {
                name: "priority".into(),
                old: Some(json!(3)),
                new: Some(json!(1)),
            },
            ChangeItem::Field {
                name: "assignee".into(),
                old: None,
                new: Some(json!("Jo Smith")),
            },
            ChangeItem::Title,
            ChangeItem::Description(DescChange::Replaced),
            ChangeItem::Set {
                name: "labels".into(),
                added: vec!["m1".into(), "cli".into()],
                removed: vec!["core".into()],
            },
            ChangeItem::Set {
                name: "deps".into(),
                added: vec![id(5)],
                removed: vec![id(6)],
            },
        ],
        unchanged: vec!["type".into()],
        resolutions: (0..2)
            .map(|i| Resolution {
                conflict: format!("cf-{i:012x}"),
                choice: "ours".into(),
                effect: "priority 1->3".into(),
                skipped: false,
            })
            .collect(),
        new_conflicts: vec![ex::desc_conflict()],
    };
    v.push(("`update`", body(Reply::Update(te::update(&update)))));
    let comment = te::update(&UpdateOut {
        ticket: id(0),
        ..Default::default()
    });
    v.push(("`comment`", body(Reply::Comment(comment, "w".repeat(32)))));
    let handoff = HandoffOut {
        ticket: id(0),
        release: Some(HandoffRelease::NotHolder {
            holder: Some(actor(4)),
        }),
        status: Some(("in_progress".into(), "review".into())),
    };
    v.push((
        "`handoff`",
        body(Reply::Handoff(te::handoff(&handoff, now))),
    ));
    let held: Vec<ResumeTicket> = (0..10)
        .map(|i| {
            let holder = (i < 2).then(|| format!("laptop/claude-code#p7d2qa{i:02}"));
            ResumeTicket {
                detail: TicketDetail {
                    ticket: ticket(i, holder.clone()),
                    notes: vec![note("handoff", 500)],
                    ..Default::default()
                },
                claim: match holder {
                    Some(by) => ClaimState::Held { left_s: 1799, by },
                    None => ClaimState::Expired { ago_s: 7200 },
                },
            }
        })
        .collect();
    let resume = ResumeOut {
        project: "matyan".into(),
        prefix: "mt".into(),
        trusted: true,
        held,
        // mcp.md: at most 5 asks.
        asks: (0..5).map(|i| ask(i, true)).collect(),
        conflicts: (0..12).map(conflict).collect(),
        context: None,
    };
    v.push((
        "`resume`",
        body(Reply::Resume(te::resume(
            &resume,
            ME,
            Some("claude-opus-5-5"),
            now,
        ))),
    ));
    let ask_out = AskOut {
        id: "3f9a0c2e7b1d4a5c9e8f0a1b2c3d4e5f/12".into(),
        ticket: Some(id(0)),
        status: Some(("in_progress".into(), "blocked".into())),
    };
    v.push((
        "`ask_human`",
        body(Reply::AskHuman(te::ask_result(&ask_out))),
    ));
    v.push((
        "`sync`",
        body(Reply::Sync(SyncReport::Synced {
            committed: 999,
            pushed: true,
            received: 9999,
            received_tickets: 999,
            new_conflicts: (0..7).map(|i| te::conflict(&conflict(i))).collect(),
        })),
    ));
    v.push((
        "an error",
        error(ErrorOut {
            code: "E_CLAIMED",
            message: format!("{} is held by {} (lease 23h59m left)", id(0), actor(5)),
            hint: Some(
                "call next for other ready work; taking a claim from someone else is the \
                 human's call (matyan claim --takeover)"
                    .into(),
            ),
            current: None,
        }),
    ));
    v.push((
        "`E_STALE` (error + G-block)",
        error(ErrorOut {
            code: "E_STALE",
            message: format!(
                "{} changed after rev 2026-12-20T08:41:02.117Z/0 by {}: status in_progress->blocked; comment \"Wait for the index schema first.\"",
                id(0),
                actor(6)
            ),
            hint: Some("retry with the new rev if still right".into()),
            current: Some(detail(Some(ME.into()))),
        }),
    ));
    v.push(("notices", notices()));
    v
}

/// Ten notices, one of each kind, at their worst.
fn notices() -> String {
    let c = view();
    let events = [
        Notice::ClaimLost {
            ticket: id(0),
            by: actor(7),
            how: LostHow::TookOver,
        },
        Notice::Conflict(conflict(1)),
        Notice::Changed {
            ticket: id(0),
            by: actor(8),
            items: ex::changes_by_human(),
        },
        Notice::Answered {
            ask: ex::ASK.into(),
            ticket: Some(id(2)),
            by: actor(9),
            answer: long_text(300, 1000),
        },
    ];
    let mut lines: Vec<String> = events
        .iter()
        .map(|n| compact::notice_line(&c, &te::notice(n)))
        .collect();
    let status = matyan_mcp::backend::ProjectStatus {
        project: "matyan".into(),
        manifest_dir: "/home/someone/src/matyan".into(),
        trusted: false,
        ..Default::default()
    };
    lines.push(format::untrusted(&status));
    lines.push(format::sync_refused(12));
    lines.push(format::sync_stale(&matyan_mcp::backend::SyncStale {
        last_fetch_age_s: Some(200_000),
        unpushed: 42,
    }));
    lines.push(format::sync_failed(
        "fatal: unable to access the remote: could not resolve host",
    ));
    lines.push(format!(
        "! lease_expired {}: your claim ran out at 12-20T08:41Z; claim it again to keep it.",
        id(1)
    ));
    lines.push(format!(
        "! view_rejected {}: status done not applied (only a human may set it)",
        id(3)
    ));
    lines.join("\n")
}

/// Caps that the worst case of mcp.md section 9's own definition ("the counts and cuts of
/// sections 4.3 and 5, for titles of up to 80 characters and actor IDs of up to 30") exceeds,
/// with the cap proposed to the human instead. The spec's numbers assume shorter lines: 20
/// T-lines with 80-character titles are at least 491 tokens with no flags at all, 100 of them
/// at least 2,433; a Q-line at its 300-character cut is ~100 tokens and a C-line with 3
/// candidates at the 60-character value cut ~100. The test still fails if a response grows past
/// the proposed cap.
const OVER_SPEC_CAP: &[(&str, usize)] = &[
    ("`next` (list of 3)", 650),
    ("`get` (ticket)", 1800),
    ("`search` (3 results)", 3900),
    ("`resume`", 3700),
    ("`sync`", 550),
    ("`E_STALE` (error + G-block)", 1850),
];

#[test]
fn compact_responses_stay_within_their_caps() {
    let rows = spec::budgets();
    let mut table = String::from("\nresponse                       worst  spec cap  proposed\n");
    let mut over = Vec::new();
    for (label, text) in measured() {
        let row = &rows[label];
        let t = tokens(&text);
        let cap = if label == "`claim`" {
            row.cap + 15
        } else {
            row.cap
        };
        let proposed = OVER_SPEC_CAP
            .iter()
            .find(|(l, _)| *l == label)
            .map(|(_, p)| *p);
        let shown = proposed.map_or_else(String::new, |p| p.to_string());
        writeln!(table, "{label:<30} {t:>6}  {cap:>8}  {shown:>8}").unwrap();
        let allowed = proposed.unwrap_or(cap);
        if t > allowed {
            over.push(format!("{label}: {t} > {allowed}"));
        }
    }
    println!("{table}");
    assert!(over.is_empty(), "over cap: {over:#?}");
}

#[test]
fn typical_search_of_ten_is_within_250_tokens() {
    let r = SearchOut {
        query: Some("merge".into()),
        total: 10,
        offset: 0,
        tickets: (0..10)
            .map(|i| {
                let mut t = if i % 2 == 0 {
                    ex::t_k3m9x()
                } else {
                    ex::t_7f3k9()
                };
                t.id = id(i);
                t
            })
            .collect(),
    };
    let text = body(Reply::Search(
        te::search(&r, ex::now()),
        Some("merge".into()),
        0,
    ));
    let t = tokens(&text);
    println!("search, 10 typical results: {t} tokens (budget 250)");
    assert!(t <= 250, "{t}");
}
