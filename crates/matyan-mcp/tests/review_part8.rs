//! Regression tests from the review of the MCP server (part 8): notices that a write used to
//! swallow, the `view_rejected` form, hostile client input, panics in a call, untrusted
//! projects and invalid data.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use common::client::Client;
use common::project::{HUMAN, Project, env_for};
use matyan_engine::clock::{Clock, TestClock};
use matyan_engine::ops::{ClaimRequest, UpdateRequest};
use matyan_engine::{ActorEnv, OpenOptions};
use matyan_mcp::EngineBackend;
use serde_json::{Value, json};

/// The ticket ID in `created <id> ...`.
fn created_id(text: &str) -> String {
    text.strip_prefix("created ")
        .and_then(|r| r.split(' ').next())
        .unwrap_or_else(|| panic!("not a create response: {text}"))
        .to_string()
}

async fn create(c: &mut Client, args: Value) -> String {
    let (text, err) = c.call("create", args).await;
    assert!(!err, "{text}");
    created_id(text.lines().last().unwrap().trim_start_matches("! "))
}

#[tokio::test]
async fn a_lost_claim_is_reported_when_the_next_call_writes_to_the_ticket() {
    let p = Project::dir_mode();
    let mut c = p.client("claude-code", "k3m9x2tw").await;
    let taken = create(&mut c, json!({"title": "Taken over"})).await;
    let expired = create(&mut c, json!({"title": "Lease runs out"})).await;
    c.call("claim", json!({"id": taken})).await;
    c.call("claim", json!({"id": expired, "lease_s": 60})).await;

    // The human takes one claim over; the agent's next call updates that very ticket.
    let mut human = p.human();
    human
        .claim(&ClaimRequest {
            id: taken.clone(),
            takeover: true,
            ..ClaimRequest::default()
        })
        .unwrap();
    let (text, err) = c.call("update", json!({"id": taken, "priority": 1})).await;
    assert!(!err, "{text}");
    assert_eq!(
        text,
        format!(
            "! claim_lost {taken}: {HUMAN} took it over. Stop working on it; your notes and changes are kept.\nupdated {taken}: priority 2->1"
        )
    );

    // The other lease runs out and nobody else claims it: the next call says so.
    p.clock.advance(10 * 60_000);
    let (text, err) = c.call("get", json!({"id": expired})).await;
    assert!(!err, "{text}");
    let first = text.lines().next().unwrap();
    assert!(
        first.starts_with(&format!(
            "! lease_expired {expired}: your claim ran out at "
        )),
        "{text}"
    );
    // A write to it renews the claim, since this session is still the fold's holder
    // (mcp.md 3.4), and says nothing more.
    let (text, err) = c
        .call("update", json!({"id": expired, "priority": 1}))
        .await;
    assert!(!err, "{text}");
    assert!(!text.starts_with('!'), "{text}");
    let (text, _) = c.call("get", json!({"id": expired})).await;
    assert!(
        text.contains("[held:me"),
        "the write renewed the claim: {text}"
    );
    // Each is reported once.
    let (text, _) = c.call("search", json!({})).await;
    assert!(!text.starts_with('!'), "{text}");
    c.close().await.unwrap();
}

#[tokio::test]
async fn a_rejected_view_edit_has_the_notice_form_of_the_spec() {
    let p = Project::dir_mode();
    let mut human = p.human();
    human.config_set("human_only", json!(["done"])).unwrap();
    let mut c = p.client("claude-code", "k3m9x2tw").await;
    let t = create(&mut c, json!({"title": "Edited by hand"})).await;
    c.call("get", json!({"id": t})).await;
    let path = human.views_dir().join(format!("{t}.md"));
    let view = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, view.replace("status: todo", "status: done")).unwrap();
    // Older than the 1-second rule for views that are still being written.
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(5))
        .unwrap();
    let (text, _) = c.call("get", json!({"id": t})).await;
    assert_eq!(
        text.lines().next().unwrap(),
        format!("! view_rejected {t}: status done not applied (only a human may set it)"),
        "{text}"
    );
    c.close().await.unwrap();
}

/// The write tools that `untrusted_projects_refuse_writes_and_say_so_once` (e2e.rs) doesn't
/// call: `release`, and `next` with `claim` when no ticket is ready (mcp.md section 3.2).
#[tokio::test]
async fn untrusted_release_and_next_with_claim_are_refused() {
    let p = Project::dir_mode();
    let mut c = p.client("claude-code", "k3m9x2tw").await;
    let t = create(&mut c, json!({"title": "Held"})).await;
    c.call("claim", json!({"id": t})).await;
    p.human().revoke_trust().unwrap();
    for (tool, args) in [
        ("release", json!({"id": t})),
        ("next", json!({"claim": true})),
    ] {
        let (text, err) = c.call(tool, args).await;
        assert!(err, "{tool}: {text}");
        let error = text.lines().find(|l| !l.starts_with("! ")).unwrap();
        assert!(error.starts_with("error E_UNTRUSTED: "), "{tool}: {text}");
    }
    c.close().await.unwrap();
}

/// While a file under `ops/` is invalid, a response carries no event notice computed from the
/// rest (mcp.md section 3.1: nothing folded from a partial set of changes is served); the
/// notice comes once the data is fixed.
#[tokio::test]
async fn no_event_notices_while_the_data_is_invalid() {
    let p = Project::dir_mode();
    let mut c = p.client("claude-code", "k3m9x2tw").await;
    let t = create(&mut c, json!({"title": "Held"})).await;
    c.call("claim", json!({"id": t})).await;
    p.human()
        .update(&UpdateRequest {
            id: t.clone(),
            priority: Some(0),
            ..UpdateRequest::default()
        })
        .unwrap();
    let ops = p.root.join(".matyan-data").join("ops");
    let month = std::fs::read_dir(&ops)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name();
    let bad = ops
        .join(month)
        .join(format!("20261220T000000000Z-0-{}.json", "0".repeat(32)));
    std::fs::write(&bad, b"{\"not\":\"a change\"}\n").unwrap();

    let (text, err) = c.call("get", json!({"id": t})).await;
    assert!(err, "{text}");
    assert!(text.starts_with("error E_INVALID_DATA: "), "{text}");

    std::fs::remove_file(&bad).unwrap();
    let (text, err) = c.call("get", json!({"id": t})).await;
    assert!(!err, "{text}");
    assert_eq!(
        text.lines().next().unwrap(),
        format!("! changed {t} by {HUMAN}: priority 2->0"),
        "{text}"
    );
    c.close().await.unwrap();
}

/// A clock that panics on the `n`-th reading after [`PanicClock::arm`].
#[derive(Debug)]
struct PanicClock {
    inner: TestClock,
    countdown: AtomicUsize,
    fired: AtomicBool,
}

impl PanicClock {
    fn arm(&self, n: usize) {
        self.fired.store(false, Ordering::SeqCst);
        self.countdown.store(n, Ordering::SeqCst);
    }

    /// Disarms it; whether it panicked since [`PanicClock::arm`].
    fn disarm(&self) -> bool {
        self.countdown.store(0, Ordering::SeqCst);
        self.fired.load(Ordering::SeqCst)
    }
}

impl Clock for PanicClock {
    fn now_ms(&self) -> u64 {
        match self.countdown.load(Ordering::SeqCst) {
            0 => {}
            1 => {
                self.countdown.store(0, Ordering::SeqCst);
                self.fired.store(true, Ordering::SeqCst);
                panic!("review test: the clock panics");
            }
            n => self.countdown.store(n - 1, Ordering::SeqCst),
        }
        self.inner.now_ms()
    }
}

fn panicking_backend(p: &Project, clock: Arc<PanicClock>) -> EngineBackend {
    let root = p.root.clone();
    let home = p.home.clone();
    EngineBackend::new(
        Box::new(move || {
            let mut o = OpenOptions::with_env(&root, env_for(&home));
            let shared: Arc<dyn Clock> = clock.clone();
            o.clock = shared;
            Ok(o)
        }),
        ActorEnv {
            session: Some("k3m9x2tw".into()),
            ..ActorEnv::default()
        },
    )
}

/// A panic at any point of a tool call is answered (`E_INTERNAL`), never left without a
/// response, and the calls after it see the project as it is now.
#[tokio::test]
async fn a_panic_anywhere_in_a_call_is_answered_and_later_calls_see_fresh_data() {
    let p = Project::dir_mode();
    let clock = Arc::new(PanicClock {
        inner: p.clock.clone(),
        countdown: AtomicUsize::new(0),
        fired: AtomicBool::new(false),
    });
    let mut c = Client::start(panicking_backend(&p, clock.clone()), Default::default());
    c.initialize("claude-code").await;
    let t = create(&mut c, json!({"title": "Panics"})).await;
    let mut human = p.human();
    for (tool, args) in [
        ("get", json!({"id": t})),
        ("comment", json!({"id": t, "body": "agent note"})),
    ] {
        for n in 1.. {
            clock.arm(n);
            let (text, err) = c.call(tool, args.clone()).await;
            if !clock.disarm() {
                assert!(!err, "{tool}: {text}");
                break;
            }
            assert!(err, "{tool} at reading {n}: {text}");
            assert!(
                text.lines()
                    .any(|l| l.starts_with("error E_INTERNAL: internal error (log reference mcp-")),
                "{tool} at reading {n}: {text}"
            );
            // The next call sees a change another process wrote after the panic.
            let body = format!("human note {tool} {n}");
            human.comment(&t, &body, None).unwrap();
            let (text, err) = c.call("get", json!({"id": t})).await;
            assert!(!err, "{tool} at reading {n}: {text}");
            assert!(text.contains(&body), "{tool} at reading {n}: {text}");
        }
    }
    c.close().await.unwrap();
}

/// Lines a broken or hostile client may send. None of them stops the server, and everything it
/// writes back is a JSON-RPC 2.0 message (stdout carries protocol messages only, mcp.md
/// section 1).
#[tokio::test]
async fn hostile_lines_never_stop_the_server() {
    let p = Project::dir_mode();
    let mut c = p.client("claude-code", "k3m9x2tw").await;
    let deep = format!("{}1{}", "[".repeat(300), "]".repeat(300));
    let lines = [
        String::new(),
        "   ".into(),
        "not json".into(),
        "[]".into(),
        "42".into(),
        "\"x\"".into(),
        "null".into(),
        "{}".into(),
        r#"{"jsonrpc":"2.0"}"#.into(),
        r#"{"jsonrpc":"1.0","id":5,"method":"tools/list"}"#.into(),
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":[1,2]}"#.into(),
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"get","arguments":[1]}}"#.into(),
        r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"get","arguments":"x"}}"#.into(),
        r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":42}}"#.into(),
        r#"{"jsonrpc":"2.0","id":10,"method":"tools/call"}"#.into(),
        r#"[{"jsonrpc":"2.0","id":11,"method":"tools/list"}]"#.into(),
        r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"get","arguments":{"id":"\ud800"}}}"#.into(),
        format!(
            r#"{{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{{"name":"update","arguments":{{"id":"mt-x","fields":{{"a":{deep}}}}}}}}}"#
        ),
        r#"{"jsonrpc":"2.0","id":14,"result":{}}"#.into(),
        r#"{"jsonrpc":"2.0","id":15,"error":{"code":1,"message":"x"}}"#.into(),
        r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":999}}"#.into(),
        r#"{"jsonrpc":"2.0","method":"no/such/notification"}"#.into(),
        r#"{"jsonrpc":"2.0","id":{"a":1},"method":"tools/list"}"#.into(),
        r#"{"jsonrpc":"2.0","id":16,"method":"resources/read","params":{"uri":""}}"#.into(),
        r#"{"jsonrpc":"2.0","id":17,"method":"resources/read","params":{}}"#.into(),
        r#"{"jsonrpc":"2.0","id":18,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"other","version":"1"}}}"#.into(),
    ];
    for l in &lines {
        c.send_raw(l).await;
    }
    // Everything up to the answer of a last request is protocol.
    c.send(&json!({"jsonrpc": "2.0", "id": 1000, "method": "tools/list"}))
        .await;
    loop {
        let m = c.recv().await;
        assert_eq!(m["jsonrpc"], "2.0", "{m}");
        if m["id"] == json!(1000) {
            assert_eq!(m["result"]["tools"].as_array().unwrap().len(), 12, "{m}");
            break;
        }
    }
    // The server still works, as the same session (a second initialize changes nothing).
    let (text, err) = c.call("resume", json!({})).await;
    assert!(!err, "{text}");
    assert!(
        text.starts_with("you: laptop/claude-code#k3m9x2tw;"),
        "{text}"
    );
    c.close().await.unwrap();
}

/// Edge and hostile values for every tool: each call is answered, as a result or a JSON-RPC
/// error for a value of the wrong type, and none is an internal error.
#[tokio::test]
async fn hostile_arguments_are_answered_without_internal_errors() {
    let p = Project::dir_mode();
    let mut c = p.client("claude-code", "k3m9x2tw").await;
    let t = create(
        &mut c,
        json!({"title": "Target", "description": "one\ntwo\n"}),
    )
    .await;
    let long = "x".repeat(10_000);
    let calls: Vec<(&str, Value)> = vec![
        ("next", json!({"limit": 20})),
        ("next", json!({"limit": 21})),
        ("next", json!({"limit": -1})),
        ("next", json!({"limit": i64::MAX})),
        ("next", json!({"limit": u64::MAX})),
        ("next", json!({"limit": 1.5})),
        ("next", json!({"lease_s": 59, "claim": true})),
        ("next", json!({"labels": ["", "\u{1F600}"], "type": ""})),
        ("next", json!({"detail": "FULL"})),
        ("get", json!({"id": ""})),
        ("get", json!({"id": " "})),
        ("get", json!({"id": "mt-"})),
        ("get", json!({"id": "cf-"})),
        ("get", json!({"id": "q-"})),
        ("get", json!({"id": "q-0"})),
        ("get", json!({"id": "q-zzzzzz"})),
        ("get", json!({"id": long})),
        ("get", json!({"id": "mt-\u{1F600}"})),
        ("get", json!({"id": "../../etc/passwd"})),
        ("get", json!({"id": "T-0003"})),
        ("get", json!({"id": "\u{0000}"})),
        ("get", json!({"id": t, "detail": "full"})),
        ("search", json!({"query": "\""})),
        ("search", json!({"query": "*"})),
        ("search", json!({"query": "\"unterminated"})),
        ("search", json!({"query": "AND"})),
        ("search", json!({"query": "NOT x"})),
        ("search", json!({"query": "a OR"})),
        ("search", json!({"query": "( )"})),
        ("search", json!({"query": "NEAR(a b"})),
        ("search", json!({"query": "title:x"})),
        ("search", json!({"query": "^x -y +z"})),
        ("search", json!({"query": "\u{1F600}*"})),
        ("search", json!({"query": long})),
        ("search", json!({"query": ""})),
        ("search", json!({"offset": i64::MAX})),
        ("search", json!({"offset": -1})),
        ("search", json!({"limit": 0})),
        ("search", json!({"status": ["nope"], "category": []})),
        (
            "search",
            json!({"labels": [""], "type": "", "held": "agent", "has": ["conflict", "ask"]}),
        ),
        (
            "search",
            json!({"include_deleted": true, "detail": "full", "limit": 100}),
        ),
        ("claim", json!({"id": "mt-zzzzz"})),
        ("claim", json!({"id": t, "if_rev": "garbage"})),
        (
            "claim",
            json!({"id": t, "if_rev": "2026-12-20T00:00:00.000Z/0"}),
        ),
        ("claim", json!({"id": t, "if_status": "nope"})),
        ("claim", json!({"id": t, "lease_s": 86_401})),
        ("claim", json!({"id": t, "lease_s": 60})),
        ("release", json!({"id": t, "if_rev": "x"})),
        ("release", json!({"id": t, "status": "nope"})),
        ("create", json!({"title": "x".repeat(200)})),
        ("create", json!({"title": "x".repeat(201)})),
        ("create", json!({"title": "\u{1F600}".repeat(200)})),
        ("create", json!({"title": "a\u{2028}b\tc\u{0007}"})),
        ("create", json!({"title": "[bracket"})),
        (
            "create",
            json!({"title": "big", "description": "x".repeat(65_537)}),
        ),
        ("create", json!({"title": "p", "priority": 5})),
        ("create", json!({"title": "p", "priority": -1})),
        ("create", json!({"title": "l", "links": ["nocolon"]})),
        ("create", json!({"title": "l", "links": ["related:"]})),
        ("create", json!({"title": "l", "links": [":x"]})),
        ("create", json!({"title": "d", "deps": ["mt-zzzzz"]})),
        ("create", json!({"title": "d", "blocks": ["mt-zzzzz"]})),
        (
            "create",
            json!({"title": "d", "discovered_from": "mt-zzzzz"}),
        ),
        ("create", json!({"title": "s", "status": "nope"})),
        ("create", json!({"title": "s", "type": "Bad Type"})),
        ("create", json!({"title": "s", "labels": ["a b", ",", ""]})),
        ("create", json!({"title": "s", "assignee": "a\nb"})),
        ("update", json!({"id": t, "fields": {"": 1}})),
        ("update", json!({"id": t, "fields": {"title": "x"}})),
        ("update", json!({"id": t, "fields": {"a b": 1}})),
        (
            "update",
            json!({"id": t, "fields": {"x": {"deep": [1, 2, {"y": null}]}}}),
        ),
        ("update", json!({"id": t, "fields": {"x": null}})),
        ("update", json!({"id": t, "deps": [format!("+{t}")]})),
        ("update", json!({"id": t, "deps": ["+mt-zzzzz"]})),
        ("update", json!({"id": t, "links": ["+bad"]})),
        ("update", json!({"id": t, "labels": ["+", "-"]})),
        (
            "update",
            json!({"id": t, "description_edits": [{"old": "zzz", "new": "y"}]}),
        ),
        (
            "update",
            json!({"id": t, "description_edits": [{"old": "one", "new": "x".repeat(70_000)}]}),
        ),
        (
            "update",
            json!({"id": t, "description_append": "x".repeat(65_536)}),
        ),
        ("update", json!({"id": t, "resolve": ["cf-000000000000"]})),
        ("update", json!({"id": t, "resolve": ["nope"]})),
        (
            "update",
            json!({"id": t, "resolve": ["cf-000000000000"], "pick": "zz"}),
        ),
        (
            "update",
            json!({"id": t, "resolve": ["cf-000000000000"], "choice": "ours"}),
        ),
        ("update", json!({"id": t, "priority": 1, "if_rev": "nope"})),
        ("update", json!({"id": t, "title": ""})),
        ("update", json!({"id": t, "status": "nope"})),
        ("update", json!({"id": t, "assignee": null})),
        ("update", json!({"id": t, "deleted": false})),
        ("comment", json!({"id": t, "body": "x", "kind": "Bad"})),
        (
            "comment",
            json!({"id": t, "body": "x", "kind": "x".repeat(33)}),
        ),
        ("comment", json!({"id": t, "body": "x".repeat(65_537)})),
        ("comment", json!({"id": t, "body": " "})),
        ("handoff", json!({"id": t, "body": "x", "status": "nope"})),
        (
            "handoff",
            json!({"id": "mt-zzzzz", "body": "x", "release": true}),
        ),
        ("resume", json!({"limit": 50, "detail": "full"})),
        ("resume", json!({"limit": 51})),
        ("ask_human", json!({"question": "x".repeat(4097)})),
        (
            "ask_human",
            json!({"question": "q", "options": vec!["o"; 11]}),
        ),
        ("ask_human", json!({"question": "q", "options": [""]})),
        (
            "ask_human",
            json!({"question": "q", "options": ["x".repeat(201)]}),
        ),
        ("ask_human", json!({"question": "q", "ticket": "mt-zzzzz"})),
        (
            "ask_human",
            json!({"question": "q", "ticket": "mt-zzzzz", "block": true}),
        ),
        ("sync", json!({"push": false})),
        ("update", json!({"id": t, "deleted": true})),
        ("update", json!({"id": t, "priority": 3})),
        ("claim", json!({"id": t})),
        ("update", json!({"id": t, "deleted": false, "priority": 3})),
    ];
    let mut bad = Vec::new();
    for (tool, args) in &calls {
        let r = c
            .request("tools/call", json!({"name": tool, "arguments": args}))
            .await;
        let outcome = match (r.get("result"), r.get("error")) {
            (Some(res), None) => res["content"][0]["text"].as_str().unwrap_or("").to_string(),
            (None, Some(e)) if e["code"] == -32602 => continue,
            _ => format!("unexpected message {r}"),
        };
        let shown: String = args.to_string().chars().take(120).collect();
        if outcome.contains("E_INTERNAL") || outcome.starts_with("unexpected") {
            bad.push(format!("{tool} {shown}: {outcome}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    // The server still answers.
    let (text, err) = c.call("get", json!({"id": t})).await;
    assert!(!err, "{text}");
    c.close().await.unwrap();
}
