//! The example project of mcp.md section 5: project `matyan`, prefix `mt`. This session is
//! `laptop/claude-code#k3m9x2tw`; `#p7d2qa5e` is an earlier session of the same agent;
//! `desk/ghevond` is the human; `desk/codex#h4n8wr3c` is another agent.
//!
//! Each function returns the data of one example (in the model of `view.rs`); the examples are independent snapshots,
//! so the same ticket can differ between them.

#![allow(dead_code)]

use super::view::*;
use matyan_core::Hlc;
use serde_json::json;

pub const ME: &str = "laptop/claude-code#k3m9x2tw";
pub const SESSION: &str = "k3m9x2tw";
pub const OTHER_SESSION: &str = "laptop/claude-code#p7d2qa5e";
pub const HUMAN: &str = "desk/ghevond";
pub const CODEX: &str = "desk/codex#h4n8wr3c";
pub const ASK: &str = "3f9a0c2e7b1d4a5c9e8f0a1b2c3d4e5f/0";

/// Milliseconds of a UTC time written `YYYY-MM-DDTHH:MM:SS.mmmZ`.
pub fn ms(time: &str) -> u64 {
    format!("{time}/0").parse::<Hlc>().expect("time").wall_ms
}

/// "Now" in the examples: the claim of `next {"claim":true}`.
pub fn now() -> u64 {
    ms("2026-12-20T08:41:02.117Z")
}

pub fn s(v: &str) -> String {
    v.to_string()
}

pub fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

pub const DESC_9A1CD: &str = "Generate HLCs as in format.md section 5, under the project write lock.\nWarn when a change's wall time is more than 10 minutes ahead.\n- [ ] generation under the write lock\n- [ ] skew warning in doctor and status\n";

pub const HANDOFF_9A1CD: &str = "Done: Hlc type, parse and format, ordering tests.\nNext: generation under the write lock.\nFiles: crates/matyan-core/src/hlc.rs";

pub const CONTEXT: &str = "Rust 2024, cargo workspace in crates/. Run `cargo test --workspace` before\nevery commit. Commit messages end with a `Ticket: <id>` trailer. The spec in\ndocs/spec/ is the source of truth: propose spec changes in a ticket comment,\ndon't edit docs/spec/ yourself. Keep dependencies small and explain every new\ncrate in the ticket.";

pub fn t_9a1cd() -> Ticket {
    Ticket {
        id: s("mt-9a1cd"),
        status: s("todo"),
        priority: Some(0),
        title: s("HLC generation and clock-skew warning"),
        ticket_type: Some(s("task")),
        labels: strings(&["core", "m1"]),
        deps: vec![Dep {
            id: s("mt-2b8xq"),
            status: s("done"),
        }],
        links: strings(&["discovered_from:mt-7f3k9"]),
        rev: s("2026-12-19T23:50:11.204Z/0"),
        by: s(OTHER_SESSION),
        ..Default::default()
    }
}

pub fn t_k3m9x() -> Ticket {
    Ticket {
        id: s("mt-k3m9x"),
        status: s("todo"),
        priority: Some(1),
        title: s("Merge3 test vectors from format.md 8.5"),
        conflicts: 1,
        ticket_type: Some(s("task")),
        labels: strings(&["core", "testvectors"]),
        deps: vec![Dep {
            id: s("mt-7f3k9"),
            status: s("done"),
        }],
        rev: s("2026-12-20T08:03:12.550Z/0"),
        by: s(HUMAN),
        ..Default::default()
    }
}

pub fn t_v7c2d() -> Ticket {
    Ticket {
        id: s("mt-v7c2d"),
        status: s("todo"),
        priority: Some(2),
        title: s("CLI list and show output"),
        ticket_type: Some(s("task")),
        labels: strings(&["cli"]),
        rev: s("2026-12-19T21:02:40.019Z/0"),
        by: s(HUMAN),
        ..Default::default()
    }
}

pub fn t_2b8xq() -> Ticket {
    Ticket {
        id: s("mt-2b8xq"),
        status: s("review"),
        priority: Some(1),
        title: s("Index schema and merge bookkeeping"),
        ticket_type: Some(s("task")),
        labels: strings(&["index"]),
        rev: s("2026-12-19T22:10:05.300Z/0"),
        by: s(OTHER_SESSION),
        ..Default::default()
    }
}

pub fn t_7f3k9() -> Ticket {
    Ticket {
        id: s("mt-7f3k9"),
        status: s("in_progress"),
        priority: Some(1),
        title: s("Fold engine with per-field merge rules"),
        held_by: Some(s(CODEX)),
        ticket_type: Some(s("task")),
        labels: strings(&["core"]),
        lease: Some(Lease::Left(21 * 60 + 30)),
        rev: s("2026-12-20T08:32:30.000Z/0"),
        by: s(CODEX),
        ..Default::default()
    }
}

pub fn handoff_9a1cd() -> Note {
    Note {
        kind: s("handoff"),
        actor: s(OTHER_SESSION),
        time_ms: ms("2026-12-19T23:50:11.204Z"),
        body: s(HANDOFF_9A1CD),
    }
}

pub fn priority_conflict() -> Conflict {
    Conflict {
        id: s("cf-3a9c1e0b2d4f"),
        ticket: s("mt-k3m9x"),
        kind: ConflictKind::Field {
            field: s("priority"),
        },
        candidates: vec![
            Candidate {
                ours: true,
                value: Some(json!(3)),
                deletes: false,
                actor: s(ME),
                time_ms: ms("2026-12-20T00:02:41.000Z"),
            },
            Candidate {
                ours: false,
                value: Some(json!(1)),
                deletes: false,
                actor: s(HUMAN),
                time_ms: ms("2026-12-20T00:03:05.000Z"),
            },
        ],
        standing: Some(1),
        resolved_by: None,
    }
}

pub fn desc_conflict() -> Conflict {
    Conflict {
        id: s("cf-81d0c4a9e2b7"),
        ticket: s("mt-9a1cd"),
        kind: ConflictKind::Desc,
        candidates: vec![
            Candidate {
                ours: true,
                value: None,
                deletes: false,
                actor: s(ME),
                time_ms: ms("2026-12-20T08:50:20.000Z"),
            },
            Candidate {
                ours: false,
                value: None,
                deletes: false,
                actor: s(HUMAN),
                time_ms: ms("2026-12-20T08:52:02.000Z"),
            },
        ],
        standing: None,
        resolved_by: None,
    }
}

// ------------------------------------------------------------------ examples

/// `next {}`.
pub fn next() -> NextOut {
    NextOut {
        you_hold: vec![],
        ready: 5,
        tickets: vec![t_9a1cd(), t_k3m9x(), t_v7c2d()],
        claimed: None,
    }
}

/// mt-9a1cd right after this session claimed it.
pub fn detail_9a1cd_claimed() -> TicketDetail {
    let mut t = t_9a1cd();
    t.status = s("in_progress");
    t.held_by = Some(s(ME));
    t.lease = Some(Lease::Left(1800));
    t.rev = s("2026-12-20T08:41:02.117Z/0");
    t.by = s(ME);
    TicketDetail {
        ticket: t,
        description: s(DESC_9A1CD),
        desc_head: Some(s("9d1e0c2b3a4f5e6d7c8b9a0f1e2d3c4b")),
        notes: vec![handoff_9a1cd()],
        created: Some(Stamp {
            hlc: s("2026-12-19T20:11:00.000Z/0"),
            actor: s(HUMAN),
        }),
        claim_since: Some(s("2026-12-20T08:41:02.117Z/0")),
        ..Default::default()
    }
}

pub fn claim_9a1cd() -> ClaimOut {
    ClaimOut {
        ticket: s("mt-9a1cd"),
        kind: ClaimKind::Claimed,
        status: Some((s("todo"), s("in_progress"))),
        lease_s: 1800,
        local_until_sync: true,
    }
}

/// `next {"claim":true}`.
pub fn next_claim() -> NextOut {
    NextOut {
        you_hold: vec![],
        ready: 5,
        tickets: vec![],
        claimed: Some(NextClaimed {
            claim: claim_9a1cd(),
            more_ready: 4,
            detail: detail_9a1cd_claimed(),
        }),
    }
}

/// `get {"id":"mt-k3m9x"}`.
pub fn get() -> TicketDetail {
    TicketDetail {
        ticket: t_k3m9x(),
        conflicts: vec![priority_conflict()],
        description: s(
            "Write golden vectors for merge3 (format.md 8.5): clean merges, overlaps,\nempty base, trailing text without a final line feed. Each vector applies\nits ops in 5 shuffled orders.\n",
        ),
        desc_head: Some(s("1f2e3d4c5b6a79880a1b2c3d4e5f6a7b")),
        notes: vec![Note {
            kind: s("comment"),
            actor: s(HUMAN),
            time_ms: ms("2026-12-20T08:03:12.550Z"),
            body: s("Priority 1: the fold tests depend on these."),
        }],
        ..Default::default()
    }
}

/// `get {"id":"cf-81d0c4a9e2b7"}`.
pub fn get_conflict() -> Conflict {
    desc_conflict()
}

/// The detail `get` reads for the description conflict: the one overlapping hunk of a's and
/// b's versions of DESC_9A1CD, and the revision note of b's change.
pub fn get_conflict_detail() -> matyan_engine::ConflictDetail {
    let a = DESC_9A1CD.replace("- [ ] skew warning", "- [x] skew warning");
    let b = DESC_9A1CD.replace("doctor and status", "doctor only");
    matyan_engine::ConflictDetail {
        deleted: false,
        hunks: vec![matyan_engine::HunkDto {
            line: 4,
            base: strings(&["- [ ] skew warning in doctor and status"]),
            sides: vec![
                strings(&["- [x] skew warning in doctor and status"]),
                strings(&["- [ ] skew warning in doctor only"]),
            ],
        }],
        revision_note: Some(s("rev:5c0e9d7b31aa4f20b8c6d1e2f3a4b5c6")),
        texts: vec![(s("a"), a), (s("b"), b)],
    }
}

/// `search {"query":"merge"}`.
pub fn search() -> SearchOut {
    SearchOut {
        query: Some(s("merge")),
        total: 3,
        offset: 0,
        tickets: vec![t_k3m9x(), t_2b8xq(), t_7f3k9()],
    }
}

/// `claim {"id":"mt-v7c2d"}`.
pub fn claim() -> ClaimOut {
    ClaimOut {
        ticket: s("mt-v7c2d"),
        kind: ClaimKind::Claimed,
        status: Some((s("todo"), s("in_progress"))),
        lease_s: 1800,
        local_until_sync: true,
    }
}

/// `claim {"id":"mt-7f3k9"}` while desk/codex holds it.
pub fn error() -> ErrorOut {
    ErrorOut {
        code: "E_CLAIMED",
        message: s("mt-7f3k9 is held by desk/codex#h4n8wr3c (lease 21m left)"),
        hint: Some(s("call next for other ready work")),
        current: None,
    }
}

/// `release {"id":"mt-v7c2d"}`.
pub fn release() -> ReleaseOut {
    ReleaseOut {
        ticket: s("mt-v7c2d"),
        status: StatusOutcome::Changed {
            old: s("in_progress"),
            new: s("todo"),
        },
    }
}

/// `create {"title":"Warn on clock skew in matyan status","priority":3,...}`.
pub fn create() -> CreateOut {
    CreateOut {
        ticket: Ticket {
            id: s("mt-4hx2p"),
            status: s("todo"),
            priority: Some(3),
            title: s("Warn on clock skew in matyan status"),
            ticket_type: Some(s("task")),
            labels: strings(&["core"]),
            links: strings(&["discovered_from:mt-9a1cd"]),
            rev: s("2026-12-20T08:44:10.000Z/0"),
            by: s(ME),
            ..Default::default()
        },
        claimed_lease_s: None,
    }
}

/// `update {"id":"mt-k3m9x","labels":["+m1"],"resolve":["cf-3a9c1e0b2d4f"],"choice":"keep"}`.
pub fn update() -> UpdateOut {
    UpdateOut {
        ticket: s("mt-k3m9x"),
        items: vec![ChangeItem::Set {
            name: s("labels"),
            added: strings(&["m1"]),
            removed: vec![],
        }],
        resolutions: vec![Resolution {
            conflict: s("cf-3a9c1e0b2d4f"),
            choice: s("keep"),
            effect: s("priority stays 1"),
            skipped: false,
        }],
        ..Default::default()
    }
}

/// `update {"id":"mt-9a1cd","status":"review","description_edits":[...]}`.
pub fn update_desc() -> UpdateOut {
    UpdateOut {
        ticket: s("mt-9a1cd"),
        items: vec![
            ChangeItem::Field {
                name: s("status"),
                old: Some(json!("in_progress")),
                new: Some(json!("review")),
            },
            ChangeItem::Description(DescChange::Edits(1)),
        ],
        ..Default::default()
    }
}

/// `handoff {"id":"mt-9a1cd",...,"release":true}` on a ticket in review.
pub fn handoff() -> HandoffOut {
    HandoffOut {
        ticket: s("mt-9a1cd"),
        release: Some(HandoffRelease::Released(StatusOutcome::Stays(s("review")))),
        status: None,
    }
}

/// `resume {"model":"claude-opus-5-5"}`.
pub fn resume() -> ResumeOut {
    let mut held_9a1cd = t_9a1cd();
    held_9a1cd.status = s("in_progress");
    held_9a1cd.held_by = Some(s(OTHER_SESSION));
    held_9a1cd.lease = Some(Lease::Left(12 * 60 + 40));
    ResumeOut {
        project: s("matyan"),
        prefix: s("mt"),
        trusted: true,
        held: vec![
            ResumeTicket {
                detail: TicketDetail {
                    ticket: held_9a1cd,
                    notes: vec![handoff_9a1cd()],
                    ..Default::default()
                },
                claim: ClaimState::Held {
                    left_s: 12 * 60 + 40,
                    by: s(OTHER_SESSION),
                },
            },
            ResumeTicket {
                detail: TicketDetail {
                    ticket: t_2b8xq(),
                    notes: vec![Note {
                        kind: s("handoff"),
                        actor: s(OTHER_SESSION),
                        time_ms: ms("2026-12-19T22:09:40.000Z"),
                        body: s("Ready for review: schema v1, rebuild test. Open: FTS5 tokenizer."),
                    }],
                    ..Default::default()
                },
                claim: ClaimState::Released {
                    at_ms: ms("2026-12-19T22:10:05.300Z"),
                },
            },
        ],
        asks: vec![Ask {
            id: s(ASK),
            ticket: Some(s("mt-2b8xq")),
            actor: s(OTHER_SESSION),
            time_ms: ms("2026-12-19T22:05:00.000Z"),
            question: s("Use the unicode61 tokenizer for FTS5?"),
            options: strings(&["yes", "trigram"]),
            answer: Some(Answer {
                actor: s(HUMAN),
                time_ms: ms("2026-12-20T08:02:10.000Z"),
                text: s("yes"),
            }),
        }],
        conflicts: vec![],
        context: Some(s(CONTEXT)),
    }
}

/// `ask_human {"question":"...","options":[...],"ticket":"mt-4hx2p"}`.
pub fn ask_human() -> AskOut {
    AskOut {
        id: s(ASK),
        ticket: Some(s("mt-4hx2p")),
        status: None,
    }
}

/// The new conflicts of `sync {}` (committed 3, pushed; received 7 changes on 4 tickets).
pub fn sync_conflicts() -> Vec<Conflict> {
    vec![desc_conflict()]
}

pub fn changes_by_human() -> Vec<ChangeItem> {
    vec![
        ChangeItem::Field {
            name: s("status"),
            old: Some(json!("in_progress")),
            new: Some(json!("blocked")),
        },
        ChangeItem::Note {
            kind: s("comment"),
            body: s("Wait for the index schema first."),
        },
    ]
}

/// mt-9a1cd after the human blocked it (the `E_STALE` example).
pub fn detail_9a1cd_blocked() -> TicketDetail {
    let mut t = t_9a1cd();
    t.status = s("blocked");
    t.held_by = Some(s(ME));
    t.links = vec![];
    t.lease = Some(Lease::Left(24 * 60 + 10));
    t.rev = s("2026-12-20T08:47:30.902Z/0");
    t.by = s(HUMAN);
    TicketDetail {
        ticket: t,
        notes: vec![Note {
            kind: s("comment"),
            actor: s(HUMAN),
            time_ms: ms("2026-12-20T08:47:30.902Z"),
            body: s("Wait for the index schema first."),
        }],
        ..Default::default()
    }
}

/// `update {"id":"mt-9a1cd","status":"review","if_rev":"2026-12-20T08:41:02.117Z/0"}`.
pub fn stale() -> ErrorOut {
    ErrorOut {
        code: "E_STALE",
        message: s(
            "mt-9a1cd changed after rev 2026-12-20T08:41:02.117Z/0 by desk/ghevond: status in_progress->blocked; comment \"Wait for the index schema first.\"",
        ),
        hint: Some(s("retry with the new rev if still right")),
        current: Some(detail_9a1cd_blocked()),
    }
}

/// The notices of mcp.md section 5.13.
pub fn notices() -> Vec<Notice> {
    vec![
        Notice::Changed {
            ticket: s("mt-9a1cd"),
            by: s(HUMAN),
            items: changes_by_human(),
        },
        Notice::Answered {
            ask: s(ASK),
            ticket: Some(s("mt-4hx2p")),
            by: s(HUMAN),
            answer: s("doctor only"),
        },
    ]
}
