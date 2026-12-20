//! The CLI's `--compact` notices are the MCP server's (mcp.md section 4.5, cli.md section 7):
//! in the order of the table (state notices included), at most 10 with the rest held in the
//! session file for the next command, conflicts shown in the body not notified again, and the
//! session's own description write recorded as its base.

mod common;

use common::*;

const AGENT: &str = "claude-code";

fn notice_lines(stdout: &str) -> Vec<&str> {
    stdout.lines().take_while(|l| l.starts_with("! ")).collect()
}

#[test]
fn more_than_ten_notices_are_held_for_the_next_command() {
    let w = World::new();
    let m = w.laptop();
    let mut asks = Vec::new();
    for i in 0..12 {
        let v = m.agent_json(AGENT, "s1", &["ask", &format!("Question {i}?")]);
        asks.push(v["ask"]["short"].as_str().unwrap().to_string());
    }
    for q in &asks {
        m.ok(&["answer", q, "yes"]);
    }
    let o = m.agent_ok(AGENT, "s1", &["next"]);
    let n = notice_lines(&o.stdout);
    assert_eq!(n.len(), 11, "{}", o.stdout);
    assert!(
        n[..10].iter().all(|l| l.starts_with("! answered q-")),
        "{}",
        o.stdout
    );
    assert_eq!(n[10], "! more: 2 notices held for the next call");
    // The held two come with the next command, and then nothing more.
    let o = m.agent_ok(AGENT, "s1", &["next"]);
    let n = notice_lines(&o.stdout);
    assert_eq!(n.len(), 2, "{}", o.stdout);
    assert!(
        n.iter().all(|l| l.starts_with("! answered q-")),
        "{}",
        o.stdout
    );
    let o = m.agent_ok(AGENT, "s1", &["next"]);
    assert!(notice_lines(&o.stdout).is_empty(), "{}", o.stdout);
}

#[test]
fn state_notices_come_first_and_once_per_session() {
    let w = World::new();
    let m = w.laptop();
    let v = m.agent_json(AGENT, "s1", &["ask", "Which tokenizer?"]);
    let q = v["ask"]["short"].as_str().unwrap().to_string();
    m.ok(&["answer", &q, "unicode61"]);
    m.ok(&["trust", "--revoke"]);
    // The event came first, the state notice after it; the response sends them in table
    // order.
    let o = m.agent_ok(AGENT, "s1", &["next"]);
    let n = notice_lines(&o.stdout);
    assert_eq!(n.len(), 2, "{}", o.stdout);
    assert!(
        n[0].starts_with("! untrusted: project demo is not trusted on this machine;"),
        "{}",
        o.stdout
    );
    assert!(
        n[1].starts_with(&format!("! answered {q} by laptop/alice: ")),
        "{}",
        o.stdout
    );
    // Sent once per session while the state lasts...
    let o = m.agent_ok(AGENT, "s1", &["next"]);
    assert!(notice_lines(&o.stdout).is_empty(), "{}", o.stdout);
    // ...while a command without a session is a new session each time.
    let mut c = m.cmd(&["next"]);
    c.env("MATYAN_AGENT", AGENT);
    let o = output(c);
    assert!(o.stdout.starts_with("! untrusted: "), "{}", o.stdout);
}

#[test]
fn a_conflict_shown_in_the_body_is_not_notified_again() {
    let w = World::new();
    let laptop = w.laptop();
    let id = laptop.create("Shared", &[]);
    let desk = w.second(&laptop);
    laptop.agent_ok(AGENT, "s1", &["claim", &id]);
    laptop.agent_ok(AGENT, "s1", &["update", &id, "-p", "3"]);
    desk.ok(&["update", &id, "-p", "1"]);
    sync(&laptop, &desk);
    let cf = conflict_of(&laptop, "field")["id"]
        .as_str()
        .unwrap()
        .to_string();
    // `show` prints the C-line in its body, which counts as delivered.
    let o = laptop.agent_ok(AGENT, "s1", &["show", &id]);
    assert_eq!(o.stdout.matches(&cf).count(), 1, "{}", o.stdout);
    assert!(!o.stdout.contains("! conflict"), "{}", o.stdout);
    let o = laptop.agent_ok(AGENT, "s1", &["next"]);
    assert!(!o.stdout.contains(&cf), "{}", o.stdout);
}

#[test]
fn the_sessions_own_description_write_is_its_base() {
    let w = World::new();
    let m = w.laptop();
    let id = m.create("Described", &[]);
    m.agent_ok(AGENT, "s1", &["update", &id, "--desc", "one\ntwo\nthree\n"]);
    // The human adds a line after the agent's write.
    m.ok(&["update", &id, "--append", "four"]);
    // The agent rewrites its own text from what it wrote: the base is its write, so the
    // human's line is merged in, not overwritten.
    let o = m.agent_ok(AGENT, "s1", &["update", &id, "--desc", "ONE\ntwo\nthree\n"]);
    assert!(
        o.stdout.starts_with(&format!("updated {id}: description")),
        "{}",
        o.stdout
    );
    let v = m.json(&["show", &id]);
    assert_eq!(v["ticket"]["description"], "ONE\ntwo\nthree\n\nfour", "{v}");
}
