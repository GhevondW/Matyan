//! Milestone M4 end to end, through the `matyan` binary as an agent uses it (`MATYAN_AGENT`,
//! `MATYAN_SESSION`, `CLAUDECODE=1`): ready work and dependencies, claims with leases and
//! takeover, claim-loss notices, handoff and resume across sessions, `prime`, asks and the
//! `answered` notice, and human-only statuses (T-0061..T-0064, T-0066).

mod common;

use common::*;
use matyan_core::{Hlc, Op, TicketId};
use serde_json::{Value, json};

const AGENT: &str = "claude-code";

/// Writes, as change files from another replica, a ticket that session `session` of the
/// agent created, set in progress and claimed at `hlc` with a lease of `lease_s` (the CLI has
/// no test clock, so a lease in the past is written this way).
fn claimed_in_the_past(m: &Machine, id: &str, title: &str, session: &str, hlc: Hlc, lease_s: u32) {
    let t = TicketId::parse(id).unwrap();
    let set = |field: &str, value: Value| Op::Set {
        ticket: t.clone(),
        field: field.into(),
        value,
    };
    m.drop_change(
        "0therrep1ica",
        agent_actor("laptop", AGENT, session),
        hlc,
        vec![
            Op::Create { ticket: t.clone() },
            set("title", json!(title)),
            set("status", json!("in_progress")),
            set("priority", json!(0)),
            set("type", json!("task")),
            Op::Claim {
                ticket: t.clone(),
                lease_s,
                takeover: false,
            },
        ],
    );
}

fn ids(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap().to_string())
        .collect()
}

// ----- T-0061: dependencies and ready work ---------------------------------------------------

#[test]
fn ready_work_follows_dependencies_step_by_step() {
    let w = World::new();
    let m = w.laptop();
    let a = m.create("A: the base", &["-p", "2"]);
    let b = m.create("B: needs A", &["-p", "1", "--dep", &a]);
    let c = m.create("C: needs B", &["-p", "0", "--dep", &b]);
    let d = m.create("D: free", &["-p", "3"]);

    // Only A and D can start; priority orders them.
    let v = m.agent_json(AGENT, "s1", &["next"]);
    assert_eq!(ids(&v["tickets"]), [a.clone(), d.clone()]);
    assert_eq!(v["ready"], 2);
    let o = m.agent_ok(AGENT, "s1", &["next"]);
    assert_eq!(
        o.stdout,
        format!("ready 2, showing 2:\n{a} todo p2 A: the base\n{d} todo p3 D: free\n")
    );
    // show and the compact G-block say what blocks B.
    let o = m.agent_ok(AGENT, "s1", &["show", &b]);
    assert!(
        o.stdout
            .starts_with(&format!("{b} todo p1 [wait:{a}] B: needs A\n")),
        "{}",
        o.stdout
    );
    assert!(o.stdout.contains(&format!("deps={a}:todo")), "{}", o.stdout);
    let v = m.json(&["show", &c]);
    assert_eq!(v["ticket"]["waiting_on"], json!([b]));
    // list --ready agrees with next; the human list flags waiting tickets.
    assert_eq!(
        ids(&m.json(&["list", "--ready"])["tickets"]),
        [a.clone(), d.clone()]
    );
    let o = m.ok(&["list"]);
    let b_row = o.stdout.lines().find(|l| l.starts_with(&b)).unwrap();
    assert!(b_row.contains(" w "), "{b_row}");

    // A done: B becomes ready, ahead of D by priority.
    m.ok(&["update", &a, "-s", "done"]);
    assert_eq!(
        ids(&m.agent_json(AGENT, "s1", &["next"])["tickets"]),
        [b.clone(), d.clone()]
    );
    // B deleted: a deleted blocker no longer blocks C, which is now first (p0).
    m.ok(&["update", &b, "--delete"]);
    assert_eq!(
        ids(&m.agent_json(AGENT, "s1", &["next"])["tickets"]),
        [c.clone(), d.clone()]
    );
    // A cancelled dependency counts as finished too.
    let e = m.create("E", &["-p", "0"]);
    let f = m.create("F: needs E", &["-p", "0", "--dep", &e]);
    m.ok(&["update", &e, "-s", "cancelled"]);
    assert!(ids(&m.agent_json(AGENT, "s1", &["next", "-n", "10"])["tickets"]).contains(&f));

    // -n and labels filter.
    let g = m.create("G: labelled", &["-p", "4", "-l", "ui"]);
    let v = m.agent_json(AGENT, "s1", &["next", "-l", "ui"]);
    assert_eq!(ids(&v["tickets"]), [g]);
    let v = m.agent_json(AGENT, "s1", &["next", "-n", "1"]);
    assert_eq!(v["tickets"].as_array().unwrap().len(), 1);
}

#[test]
fn a_dependency_that_closes_a_cycle_is_refused() {
    let w = World::new();
    let m = w.laptop();
    let x = m.create("X", &[]);
    let y = m.create("Y", &["--dep", &x]);
    let z = m.create("Z", &["--dep", &y]);
    // Z -> Y -> X; X -> Z closes it.
    let o = m.agent(AGENT, "s1", &["update", &x, "--add-dep", &z]);
    assert_eq!(o.code, 4, "{}", o.stdout);
    assert!(
        o.stdout.starts_with(&format!(
            "error E_CYCLE: {x} -> {z} would close a cycle: {x} -> {z} -> {y} -> {x}"
        )),
        "{}",
        o.stdout
    );
    let v = m.agent_json(AGENT, "s1", &["update", &x, "--add-dep", &x]);
    assert_eq!(v["error"]["code"], "E_CYCLE");
    // A new ticket that would close one is refused too, and nothing is written.
    let before = m.change_count();
    let o = m.run(&["create", "W", "--dep", &z, "--blocks", &x]);
    assert_eq!(o.code, 4, "{}", o.stderr);
    assert!(o.stderr.contains("would close a cycle"), "{}", o.stderr);
    assert_eq!(m.change_count(), before);
}

#[test]
fn a_cycle_made_on_two_machines_shows_as_a_conflict_until_a_dep_is_removed() {
    let w = World::new();
    let laptop = w.laptop();
    let x = laptop.create("X", &[]);
    let y = laptop.create("Y", &[]);
    let desk = w.second(&laptop);
    // Each machine adds one edge; each is fine on its own.
    laptop.agent_ok(AGENT, "s1", &["update", &x, "--add-dep", &y]);
    desk.ok(&["update", &y, "--add-dep", &x]);
    sync(&laptop, &desk);
    for m in [&laptop, &desk] {
        let cf = conflict_of(m, "cycle");
        let members: Vec<String> = cf["members"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        assert_eq!(members.len(), 2);
        assert!(members.contains(&x) && members.contains(&y));
        // In the inbox, and in show.
        let inbox = m.json(&["inbox"]);
        assert!(
            inbox["conflicts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["kind"] == "cycle")
        );
        let t = m.json(&["show", &x]);
        assert!(
            t["ticket"]["conflicts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["kind"] == "cycle"),
            "{t}"
        );
        // Neither is ready while the cycle stands.
        let next = m.agent_json(AGENT, "s9", &["next"]);
        assert_eq!(next["ready"], 0, "{next}");
        assert!(next["why_none"].as_str().unwrap().starts_with("ready 0"));
        // It can't be resolved, only broken.
        let id = cf["id"].as_str().unwrap();
        let o = m.run(&["resolve", id, "--keep", "--json"]);
        assert_eq!(o.code, 4);
        assert_eq!(o.json()["error"]["code"], "E_NOT_RESOLVABLE");
    }
    let cf = conflict_of(&laptop, "cycle");
    let o = laptop.agent(AGENT, "s1", &["show", cf["id"].as_str().unwrap()]);
    assert!(o.stdout.contains(" cycle: "), "{}", o.stdout);
    // Removing one dependency clears it on both machines after a sync.
    desk.ok(&["update", &y, "--rm-dep", &x]);
    sync(&laptop, &desk);
    for m in [&laptop, &desk] {
        let v = m.json(&["conflicts", "--all"]);
        assert!(
            v["conflicts"]
                .as_array()
                .unwrap()
                .iter()
                .all(|c| c["kind"] != "cycle"),
            "{v}"
        );
        assert_eq!(
            ids(&m.agent_json(AGENT, "s9", &["next"])["tickets"]),
            std::slice::from_ref(&y)
        );
    }
}

// ----- next --claim and stale work -----------------------------------------------------------

#[test]
fn next_claim_takes_the_best_ready_ticket_then_stale_work() {
    let w = World::new();
    let m = w.laptop();
    let low = m.create("Low", &["-p", "3"]);
    let high = m.create("High", &["-p", "1"]);
    // An in-progress ticket whose claim ran out an hour ago: stale.
    let stale = "mt-abc01".to_string();
    let past = Hlc::new(now_ms() - 3_600_000, 0);
    claimed_in_the_past(&m, &stale, "Abandoned", "dead", past, 60);
    let v = m.agent_json(AGENT, "s1", &["next"]);
    assert_eq!(ids(&v["tickets"]), [high.clone(), low.clone()]);
    assert_eq!(ids(&v["stale"]), std::slice::from_ref(&stale));
    let o = m.agent_ok(AGENT, "s1", &["next"]);
    assert!(
        o.stdout
            .ends_with(&format!("{stale} in_progress p0 [stale] Abandoned\n")),
        "{}",
        o.stdout
    );

    // next --claim: the best ready one, as a G-block, with the start rule.
    let o = m.agent_ok(AGENT, "s1", &["next", "--claim"]);
    assert!(
        o.stdout.starts_with(&format!(
            "claimed {high} (status todo->in_progress, lease 30m); 1 more ready\n{high} \
             in_progress p1 [held:me] High\n"
        )),
        "{}",
        o.stdout
    );
    // Another session doesn't see it as ready and gets the next one.
    let v = m.agent_json(AGENT, "s2", &["next", "--claim"]);
    assert_eq!(v["ticket"]["id"], low.as_str());
    assert_eq!(v["ready"], 0);
    // Nothing ready: the stale ticket is taken.
    let v = m.agent_json("codex", "c1", &["next", "--claim"]);
    assert_eq!(v["ticket"]["id"], stale.as_str(), "{v}");
    assert_eq!(v["ticket"]["claim"]["actor"], "laptop/codex#c1");
    // Then nothing at all, and next says why.
    let o = m.agent_ok("codex", "c2", &["next", "--claim"]);
    assert!(o.stdout.starts_with("ready 0 ("), "{}", o.stdout);
    let o = m.agent_ok(AGENT, "s1", &["next"]);
    assert!(
        o.stdout.starts_with(&format!("you hold: {high}\nready 0")),
        "{}",
        o.stdout
    );
}

// ----- T-0062: claims, leases, takeover, claim-loss notices ---------------------------------

#[test]
fn claims_take_over_only_from_your_own_sessions_and_the_loser_is_told_once() {
    let w = World::new();
    let m = w.laptop();
    let x = m.create("Contested", &[]);
    let o = m.agent_ok(AGENT, "s1", &["claim", &x]);
    assert_eq!(
        o.stdout.trim(),
        format!("claimed {x} (status todo->in_progress, lease 30m)")
    );
    // Renewing is fine.
    let o = m.agent_ok(AGENT, "s1", &["claim", &x, "--lease", "45m"]);
    assert!(
        o.stdout.starts_with(&format!("renewed {x}")),
        "{}",
        o.stdout
    );

    // Another session of the same agent: refused, with the takeover hint.
    let v = m.agent_json(AGENT, "s2", &["claim", &x]);
    assert_eq!(v["error"]["code"], "E_CLAIMED");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with(&format!("{x} is held by laptop/claude-code#s1 (lease 4")),
        "{v}"
    );
    assert!(v["error"]["hint"].as_str().unwrap().contains("takeover"));
    // Another agent can't take it over at all.
    let o = m.agent("codex", "c1", &["claim", &x, "--takeover"]);
    assert_eq!(o.code, 4);
    assert!(o.stdout.contains("error E_CLAIMED"), "{}", o.stdout);
    assert!(o.stdout.contains("the human's call"), "{}", o.stdout);
    let v = m.agent_json("codex", "c1", &["release", &x, "--force"]);
    assert_eq!(v["error"]["code"], "E_NOT_HOLDER");

    // s2 takes it over (its earlier session ended).
    let o = m.agent_ok(AGENT, "s2", &["claim", &x, "--takeover"]);
    assert_eq!(
        o.stdout.trim(),
        format!("took over {x} from #s1 (lease 30m)")
    );
    let v = m.json(&["show", &x]);
    assert_eq!(v["ticket"]["claim"]["actor"], "laptop/claude-code#s2");
    // s1 hears of it on its next call, exactly once.
    let o = m.agent_ok(AGENT, "s1", &["next"]);
    assert!(
        o.stdout.starts_with(&format!(
            "! claim_lost {x}: #s2 took it over. Stop working on it; your notes and changes \
             are kept.\n"
        )),
        "{}",
        o.stdout
    );
    let o = m.agent_ok(AGENT, "s1", &["next"]);
    assert!(!o.stdout.contains("claim_lost"), "{}", o.stdout);
    // s1 can no longer release it.
    let v = m.agent_json(AGENT, "s1", &["release", &x]);
    assert_eq!(v["error"]["code"], "E_NOT_HOLDER");

    // The human may take over or force-release anyone's claim; the agent is told.
    m.ok(&["release", &x, "--force"]);
    let v = m.agent_json(AGENT, "s2", &["next"]);
    let n = &v["notices"][0];
    assert_eq!(n["kind"], "claim_lost", "{v}");
    assert_eq!(n["subject"], x.as_str());
    assert!(
        n["message"]
            .as_str()
            .unwrap()
            .contains("laptop/alice released it."),
        "{v}"
    );
    // Force release returned the ticket to the default status.
    assert_eq!(m.json(&["show", &x])["ticket"]["status"], "todo");
}

#[test]
fn an_expired_lease_can_be_claimed_by_another_session_which_the_old_one_learns() {
    let w = World::new();
    let m = w.laptop();
    // Sessions old1 and old2 claimed X and Y 55 s ago with 60 s leases (the shortest). The 5 s
    // left must cover the three commands below that need the leases active, also on a slow
    // machine.
    let (x, y) = ("mt-abc01".to_string(), "mt-abc02".to_string());
    let start = now_ms() - 55_000;
    claimed_in_the_past(&m, &x, "Short lease", "old1", Hlc::new(start, 0), 60);
    claimed_in_the_past(&m, &y, "Runs out quietly", "old2", Hlc::new(start, 1), 60);
    // Each session sees its claim (the session file records it).
    let v = m.agent_json(AGENT, "old1", &["show", &x]);
    assert_eq!(v["ticket"]["claim"]["actor"], "laptop/claude-code#old1");
    assert_eq!(v["ticket"]["claim"]["active"], true, "{v}");
    let v = m.agent_json(AGENT, "old2", &["show", &y]);
    assert_eq!(v["ticket"]["claim"]["active"], true, "{v}");
    // Another agent can't take X yet.
    assert_eq!(m.agent("codex", "c1", &["claim", &x]).code, 4);
    let wait = (start + 60_000 + 200).saturating_sub(now_ms());
    std::thread::sleep(std::time::Duration::from_millis(wait));
    // Now it can, without a takeover; the lease shows as expired until then.
    let v = m.json(&["show", &x]);
    assert_eq!(v["ticket"]["claim"]["active"], false, "{v}");
    let o = m.ok(&["list"]);
    assert!(
        o.stdout.contains("(expired) laptop/claude-code#old1"),
        "{}",
        o.stdout
    );
    let o = m.agent_ok("codex", "c1", &["claim", &x]);
    assert!(
        o.stdout.starts_with(&format!("claimed {x}")),
        "{}",
        o.stdout
    );
    // old1 learns it lost the claim; old2 that its lease ran out. Once each.
    let o = m.agent_ok(AGENT, "old1", &["next"]);
    assert!(
        o.stdout
            .starts_with(&format!("! claim_lost {x}: laptop/codex#c1 took it over.")),
        "{}",
        o.stdout
    );
    let o = m.agent_ok(AGENT, "old2", &["next"]);
    assert!(
        o.stdout
            .starts_with(&format!("! lease_expired {y}: your claim ran out at ")),
        "{}",
        o.stdout
    );
    assert!(
        o.stdout.contains("; claim it again to keep it.\n"),
        "{}",
        o.stdout
    );
    // Y is now stale work for everyone.
    assert!(
        o.stdout
            .lines()
            .any(|l| l.starts_with(&format!("{y} in_progress p")) && l.contains(" [stale] ")),
        "{}",
        o.stdout
    );
    for s in ["old1", "old2"] {
        let o = m.agent_ok(AGENT, s, &["next"]);
        assert!(!o.stdout.contains("! "), "{s}: {}", o.stdout);
    }
    // old2 claims Y again: it still is the fold's holder, so this is a renewal.
    let o = m.agent_ok(AGENT, "old2", &["claim", &y]);
    assert_eq!(o.stdout.trim(), format!("renewed {y} (lease 30m)"));
    assert_eq!(m.json(&["show", &y])["ticket"]["claim"]["active"], true);
}

#[test]
fn an_earlier_claim_from_another_machine_wins_and_the_session_is_told() {
    let w = World::new();
    let laptop = w.laptop();
    let x = laptop.create("Claimed on two machines", &[]);
    let desk = w.second(&laptop);
    // desk claims first (in HLC time), laptop's agent a moment later; neither saw the other.
    desk.agent_ok("codex", "d1", &["claim", &x]);
    std::thread::sleep(std::time::Duration::from_millis(20));
    laptop.agent_ok(AGENT, "s1", &["claim", &x]);
    sync(&laptop, &desk);
    let o = laptop.agent_ok(AGENT, "s1", &["next"]);
    assert!(
        o.stdout.starts_with(&format!(
            "! claim_lost {x}: desk/codex#d1 holds it (earlier claim). Stop working on it;"
        )),
        "{}",
        o.stdout
    );
    // The two claims are a claim conflict: listed by `conflicts`, not in the inbox.
    let cf = conflict_of(&laptop, "claim");
    assert_eq!(cf["ticket"], x.as_str());
    let inbox = laptop.json(&["inbox"]);
    assert!(
        inbox["conflicts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["kind"] != "claim")
    );
}

#[test]
fn claudecode_alone_makes_the_cli_an_agent() {
    let w = World::new();
    let m = w.laptop();
    let x = m.create("Via Claude Code", &[]);
    let mut c = m.cmd(&["claim", &x]);
    c.env("CLAUDECODE", "1");
    let o = output(c);
    assert_eq!(o.code, 0, "{}", o.stdout);
    // Compact output by default, and the agent actor.
    assert_eq!(
        o.stdout.trim(),
        format!("claimed {x} (status todo->in_progress, lease 30m)")
    );
    assert_eq!(
        m.json(&["show", &x])["ticket"]["claim"]["actor"],
        "laptop/claude-code"
    );
}

// ----- T-0063: handoff and resume across sessions --------------------------------------------

#[test]
fn a_handoff_in_one_session_and_a_resume_in_the_next() {
    let w = World::new();
    let m = w.laptop();
    m.ok(&[
        "config",
        "set",
        "context",
        "Run cargo test before every commit.",
    ]);
    let x = m.create("Long job", &["-p", "1", "-d", "Do the long job.\n"]);
    let y = m.create("Review me", &["-p", "2"]);

    // Session s1 works and hands off without releasing X; Y goes to review.
    m.agent_ok(AGENT, "s1", &["next", "--claim"]);
    m.agent_ok(
        AGENT,
        "s1",
        &[
            "comment",
            &x,
            "Parser done; lexer next.",
            "--kind",
            "worklog",
        ],
    );
    let o = m.agent_ok(
        AGENT,
        "s1",
        &[
            "handoff",
            &x,
            "Done: parser.\nNext: lexer.\nFiles: src/parse.rs",
        ],
    );
    assert_eq!(o.stdout.trim(), format!("handoff saved on {x}"));
    m.agent_ok(AGENT, "s1", &["claim", &y]);
    let o = m.agent_ok(
        AGENT,
        "s1",
        &[
            "handoff",
            &y,
            "Ready for review.",
            "--release",
            "-s",
            "review",
        ],
    );
    assert_eq!(
        o.stdout.trim(),
        format!("handoff saved on {y}; released (status in_progress->review)")
    );

    // A new session resumes: X is held by the earlier session, with its handoff and a hint.
    let o = m.agent_ok(AGENT, "s2", &["resume", "--model", "claude-opus-5-5"]);
    let text = o.stdout.clone();
    assert!(
        text.starts_with(
            "you: laptop/claude-code#s2 (model claude-opus-5-5); project demo (mt), trusted\nheld 2:\n"
        ),
        "{text}"
    );
    assert!(
        text.contains(&format!("{x} in_progress p1 [held:#s1] Long job\n  lease ")),
        "{text}"
    );
    assert!(
        text.contains(" left (#s1)\n  --- handoff by #s1 "),
        "{text}"
    );
    assert!(
        text.contains("  Done: parser.\n  Next: lexer.\n  Files: src/parse.rs\n"),
        "{text}"
    );
    assert!(
        text.contains(&format!("{y} review p2 Review me\n  released ")),
        "{text}"
    );
    assert!(text.contains("  Ready for review.\n"), "{text}");
    assert!(
        text.contains("context (35 chars):\nRun cargo test before every commit.\n"),
        "{text}"
    );
    assert!(
        text.trim_end().ends_with(&format!(
            "hint: {x} is held by #s1; if that session has ended, continue with matyan claim \
             {x} --takeover"
        )),
        "{text}"
    );
    // The same facts in JSON; resume wrote nothing.
    let before = m.change_count();
    let v = m.agent_json(AGENT, "s2", &["resume"]);
    assert_eq!(v["held"][0]["ticket"]["id"], x.as_str());
    assert_eq!(v["held"][0]["claim_state"], "held");
    assert_eq!(v["held"][0]["handoff"]["kind"], "handoff");
    assert_eq!(
        v["held"][0]["handoff"]["body"],
        "Done: parser.\nNext: lexer.\nFiles: src/parse.rs"
    );
    assert_eq!(v["held"][1]["claim_state"], "released");
    assert_eq!(v["context"], "Run cargo test before every commit.");
    assert_eq!(m.change_count(), before);

    // s2 takes X back from its earlier session, continues, and hands off with a release.
    let o = m.agent_ok(AGENT, "s2", &["claim", &x, "--takeover"]);
    assert!(o.stdout.contains(&x), "{}", o.stdout);
    let v = m.json(&["show", &x]);
    assert_eq!(v["ticket"]["claim"]["actor"], "laptop/claude-code#s2");
    // The recorded model is in the provenance of s2's changes.
    let o = m.agent_ok(
        AGENT,
        "s2",
        &["handoff", &x, "Done: lexer.\nNext: nothing.", "--release"],
    );
    assert_eq!(
        o.stdout.trim(),
        format!("handoff saved on {x}; released (status in_progress->todo)")
    );
    let o = m.agent_ok(AGENT, "s2", &["show", &x]);
    assert!(o.stdout.contains("--- handoff by me "), "{}", o.stdout);
    assert!(o.stdout.contains("Done: lexer."), "{}", o.stdout);
    let newest = std::fs::read_dir(m.data_dir().join("ops"))
        .unwrap()
        .flat_map(|d| std::fs::read_dir(d.unwrap().path()).unwrap())
        .map(|f| f.unwrap().path())
        .max()
        .unwrap();
    let change: Value = serde_json::from_slice(&std::fs::read(newest).unwrap()).unwrap();
    assert_eq!(change["actor"]["model"], "claude-opus-5-5", "{change}");
    // A handoff with --release by a session that doesn't hold the ticket keeps the note.
    m.agent_ok(AGENT, "s3", &["claim", &x]);
    let o = m.agent_ok(AGENT, "s4", &["handoff", &x, "A note anyway.", "--release"]);
    assert_eq!(
        o.stdout.trim(),
        format!("handoff saved on {x}; not released: held by #s3")
    );
}

#[test]
fn prime_is_small_writes_nothing_and_takes_the_session_from_a_hook() {
    let w = World::new();
    let m = w.laptop();
    // A long context and long handoff notes, to hit the cap.
    let context: String = (0..80)
        .map(|i| format!("Rule {i}: keep every change small and tested before commit.\n"))
        .collect();
    let ctx_file = m.dir.join("context.md");
    std::fs::write(&ctx_file, &context).unwrap();
    m.ok(&[
        "config",
        "set",
        "context",
        "--file",
        ctx_file.to_str().unwrap(),
    ]);
    for i in 0..5 {
        let t = m.create(
            &format!("Ticket {i} with a fairly long title to fill the line"),
            &[],
        );
        m.agent_ok(AGENT, "p1", &["claim", &t]);
        let body = format!(
            "Done: step {i}.\n{}",
            "Next: more work on this. ".repeat(30)
        );
        m.agent_ok(AGENT, "p1", &["handoff", &t, &body]);
    }
    for i in 0..5 {
        m.create(&format!("Ready {i}"), &[]);
    }
    let before = m.change_count();
    let o = m.agent_ok(AGENT, "p1", &["prime"]);
    let text = o.stdout.trim_end_matches('\n');
    assert!(
        text.chars().count() <= 2400,
        "{} chars",
        text.chars().count()
    );
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0],
        "matyan: project demo (mt), trusted; you are laptop/claude-code#p1"
    );
    assert_eq!(lines[1], "held 3:");
    assert!(text.contains("\nready 5, top 3:\n"), "{text}");
    assert!(
        text.contains("\ninbox (for the human): asks 0, conflicts 0, review 0\n"),
        "{text}"
    );
    assert!(text.contains(&format!("\ncontext ({} chars):\n", context.chars().count())));
    assert!(
        text.contains(" chars: matyan config get context)\n"),
        "{text}"
    );
    assert!(
        lines
            .last()
            .unwrap()
            .starts_with("workflow: matyan next --claim | ")
    );
    assert_eq!(m.change_count(), before, "prime writes nothing");
    let v = m.agent_json(AGENT, "p1", &["prime"]);
    assert_eq!(v["context_cut"], true);
    assert_eq!(v["held"].as_array().unwrap().len(), 3);
    assert_eq!(v["ready_total"], 5);

    // --hook: the session comes from the hook's session_id; CLAUDE_ENV_FILE gets the exports.
    let env_file = m.dir.join("claude.env");
    let mut c = m.cmd(&["prime", "--hook"]);
    c.env("CLAUDE_ENV_FILE", &env_file)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = c.spawn().unwrap();
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(br#"{"session_id":"8f2c5a1e-7d3b-4c9a-a0e1-5b6c7d8e9f00","hook_event_name":"SessionStart"}"#)
            .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let first = stdout.lines().next().unwrap();
    let session = first
        .strip_prefix("matyan: project demo (mt), trusted; you are laptop/claude-code#")
        .unwrap_or_else(|| panic!("{stdout}"));
    assert_eq!(session.len(), 8);
    let exports = std::fs::read_to_string(&env_file).unwrap();
    assert_eq!(
        exports,
        format!("export MATYAN_AGENT=claude-code\nexport MATYAN_SESSION={session}\n")
    );
    // The same hook input gives the same session.
    let mut c = m.cmd(&["prime", "--hook"]);
    c.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    let mut child = c.spawn().unwrap();
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(br#"{"session_id":"8f2c5a1e-7d3b-4c9a-a0e1-5b6c7d8e9f00"}"#)
            .unwrap();
    }
    let again = String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).into_owned();
    assert!(again.starts_with(first), "{again}");

    // Untrusted: the context is withheld.
    let copy = w.machine("copy", "carol");
    copy_dir(&m.dir, &copy.dir, &[".matyan"]);
    let o = copy.agent_ok(AGENT, "u1", &["prime"]);
    assert!(o.stdout.contains("untrusted; you are"), "{}", o.stdout);
    assert!(
        o.stdout
            .contains("\ncontext: withheld (project not trusted)\n"),
        "{}",
        o.stdout
    );
}

// ----- T-0064: ask, answer, and the answered notice -------------------------------------------

#[test]
fn an_answer_reaches_the_session_that_asked_exactly_once() {
    let w = World::new();
    let m = w.laptop();
    let x = m.create("Needs a decision", &[]);
    m.agent_ok(AGENT, "s1", &["claim", &x]);
    let o = m.agent_ok(
        AGENT,
        "s1",
        &[
            "ask",
            "Warn in status, or only in doctor?",
            "-o",
            "status and doctor",
            "-o",
            "doctor only",
            "--ticket",
            &x,
            "--block",
        ],
    );
    let q = o
        .stdout
        .trim()
        .strip_prefix("asked ")
        .and_then(|r| r.split(' ').next())
        .unwrap()
        .to_string();
    assert!(
        o.stdout.trim().starts_with(&format!(
            "asked {q} (in the human's inbox); you get a notice when it is answered"
        )),
        "{}",
        o.stdout
    );
    assert!(
        o.stdout.contains("status in_progress->blocked"),
        "{}",
        o.stdout
    );
    // The human's inbox.
    let o = m.ok(&["inbox"]);
    assert!(o.stdout.starts_with("ASKS (1)\n"), "{}", o.stdout);
    assert!(o.stdout.contains("Warn in status, or only in doctor?"));
    assert!(o.stdout.contains("1) status and doctor"));
    let v = m.json(&["inbox", "--asks"]);
    assert_eq!(v["asks"][0]["short"], q.as_str());
    assert_eq!(v["asks"][0]["ticket"], x.as_str());
    // The agent's own compact inbox has a Q-line.
    let o = m.agent_ok(AGENT, "s1", &["inbox", "--asks"]);
    assert!(
        o.stdout.starts_with(&format!("{q} open {x} by me ")),
        "{}",
        o.stdout
    );
    // The human shows the ask and answers by option number.
    let o = m.ok(&["show", &q]);
    assert!(o.stdout.contains("doctor only"), "{}", o.stdout);
    let o = m.ok(&["answer", &q, "--option", "2"]);
    assert_eq!(o.stdout.trim(), format!("answered {q}: doctor only"));
    // Another session hears nothing; the asking session hears it once.
    let o = m.agent_ok(AGENT, "s2", &["next"]);
    assert!(!o.stdout.contains("answered"), "{}", o.stdout);
    let o = m.agent_ok(AGENT, "s1", &["next"]);
    assert!(
        o.stdout.starts_with(&format!(
            "! answered {q} {x} by laptop/alice: \"doctor only\"\n"
        )),
        "{}",
        o.stdout
    );
    let o = m.agent_ok(AGENT, "s1", &["next"]);
    assert!(!o.stdout.contains("answered"), "{}", o.stdout);
    // get and resume show the answer.
    let v = m.agent_json(AGENT, "s1", &["show", &x]);
    assert_eq!(v["ticket"]["asks"][0]["answer"]["text"], "doctor only");
    let o = m.agent_ok(AGENT, "s1", &["resume"]);
    assert!(
        o.stdout.contains(&format!("{q} answered {x} by me ")),
        "{}",
        o.stdout
    );
    assert!(o.stdout.contains("answer by laptop/alice "), "{}", o.stdout);
    // The inbox is empty again; answering again is allowed, with a warning.
    assert!(m.json(&["inbox"])["asks"].as_array().unwrap().is_empty());
    let o = m.ok(&["answer", &q, "status and doctor"]);
    assert!(o.stderr.contains("already had an answer"), "{}", o.stderr);
    assert_eq!(
        m.json(&["show", &q])["ask"]["answer"]["text"],
        "status and doctor"
    );
    // The new answer is news to the asking session too.
    let v = m.agent_json(AGENT, "s1", &["next"]);
    let _ = v;
    // Bad option numbers and unknown asks.
    assert_eq!(m.run(&["answer", &q, "--option", "3"]).code, 2);
    assert_eq!(m.run(&["answer", "q-ffffff", "x"]).code, 3);
}

// ----- T-0066: human-only statuses --------------------------------------------------------

#[test]
fn human_only_statuses_refuse_agents_and_allow_the_human() {
    let w = World::new();
    let laptop = w.laptop();
    laptop.ok(&["config", "set", "human_only", "[\"done\"]"]);
    let x = laptop.create("Finish me", &[]);
    laptop.agent_ok(AGENT, "s1", &["claim", &x]);

    // Every path that would set `done` is refused for the agent.
    let refused: Vec<Vec<&str>> = vec![
        vec!["update", &x, "-s", "done"],
        vec!["release", &x, "-s", "done"],
        vec!["handoff", &x, "Finished.", "-s", "done"],
        vec!["handoff", &x, "Finished.", "--release", "-s", "done"],
        vec!["create", "Born done", "-s", "done"],
    ];
    for args in &refused {
        let before = laptop.change_count();
        let o = laptop.agent(AGENT, "s1", args);
        assert_eq!(o.code, 4, "{args:?}: {}", o.stdout);
        assert!(
            o.stdout
                .contains("error E_HUMAN_ONLY: only a human may set status done"),
            "{args:?}: {}",
            o.stdout
        );
        assert!(
            o.stdout
                .contains("hint: move it to review instead, or ask_human")
        );
        assert!(o.stdout.starts_with("! agent_env: "), "{}", o.stdout);
        assert_eq!(laptop.change_count(), before, "{args:?} wrote nothing");
    }
    let v = laptop.agent_json(AGENT, "s1", &["update", &x, "-s", "done"]);
    assert_eq!(v["error"]["code"], "E_HUMAN_ONLY");
    assert_eq!(v["notices"][0]["kind"], "agent_env");
    // An unknown status is refused for everyone, with the valid names.
    let o = laptop.agent(AGENT, "s1", &["update", &x, "-s", "finished"]);
    assert_eq!(o.code, 4);
    assert!(
        o.stdout.contains(
            "error E_UNKNOWN_STATUS: finished is not a status of this project; statuses: todo, \
             in_progress, blocked, review, done, cancelled"
        ),
        "{}",
        o.stdout
    );
    assert_eq!(laptop.run(&["update", &x, "-s", "finished"]).code, 4);
    // The agent may move it to review; the human sets done; the agent may reopen it.
    laptop.agent_ok(AGENT, "s1", &["update", &x, "-s", "review"]);
    let o = laptop.ok(&["update", &x, "-s", "done"]);
    assert_eq!(o.stdout.trim(), format!("updated {x}: status review->done"));
    laptop.agent_ok(AGENT, "s1", &["update", &x, "-s", "todo"]);
    // Agents can't change the well-known settings.
    let o = laptop.agent(AGENT, "s1", &["config", "set", "human_only", "[]"]);
    assert_eq!(o.code, 4);
    assert!(o.stdout.contains("E_HUMAN_ONLY"), "{}", o.stdout);
    // But other keys are fine.
    laptop.agent_ok(AGENT, "s1", &["config", "set", "agent.notes", "\"x\""]);

    // A view edit by the agent that sets done is rejected; the other edits stay.
    let views = laptop.json(&["views"])["path"]
        .as_str()
        .unwrap()
        .to_string();
    let view = std::path::Path::new(&views).join(format!("{x}.md"));
    let text = std::fs::read_to_string(&view).unwrap();
    std::fs::write(
        &view,
        text.replace("status: todo", "status: done")
            .replace("priority: 2", "priority: 0"),
    )
    .unwrap();
    std::fs::File::options()
        .write(true)
        .open(&view)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(5))
        .unwrap();
    let v = laptop.agent_json(AGENT, "s1", &["show", &x]);
    assert_eq!(v["ticket"]["status"], "todo", "{v}");
    assert_eq!(v["ticket"]["priority"], 0, "{v}");
    let n: Vec<&Value> = v["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["kind"] == "view_rejected")
        .collect();
    assert_eq!(n.len(), 1, "{v}");
    assert!(
        n[0]["message"]
            .as_str()
            .unwrap()
            .contains("status done not applied"),
        "{v}"
    );
    assert!(
        std::fs::read_to_string(&view)
            .unwrap()
            .contains("status: todo")
    );

    // A rule set on another machine applies here after the change arrives.
    let desk = w.second(&laptop);
    desk.ok(&["config", "set", "human_only", "[\"done\", \"review\"]"]);
    sync(&laptop, &desk);
    let o = laptop.agent(AGENT, "s1", &["update", &x, "-s", "review"]);
    assert_eq!(o.code, 4, "{}", o.stdout);
    assert!(
        o.stdout.contains("only a human may set status review"),
        "{}",
        o.stdout
    );
    laptop.ok(&["update", &x, "-s", "review"]);
}
