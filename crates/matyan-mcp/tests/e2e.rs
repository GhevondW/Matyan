//! The server end to end on a real temp project (`dir:` mode): JSON-RPC over an in-process
//! duplex pipe, `EngineBackend` behind it, the human and other agents as engines of their own.

mod common;

use common::client::Client;
use common::project::{HUMAN, Project};
use common::spec;
use matyan_engine::compact::{self, View};
use matyan_engine::ops::{AnswerRequest, ClaimRequest, UpdateRequest};
use matyan_engine::read::{ListFilter, NextQuery, SearchQuery};
use matyan_engine::{ActorEnv, Engine};
use serde_json::{Value, json};

const ME: &str = "laptop/claude-code#k3m9x2tw";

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
async fn initialize_sends_capabilities_info_and_instructions() {
    let p = Project::dir_mode();
    let mut c = Client::start(p.backend(ActorEnv::default()), Default::default());
    let r = c.initialize("claude-code").await;
    let result = &r["result"];
    assert_eq!(result["protocolVersion"], "2025-06-18");
    assert_eq!(
        result["capabilities"]["tools"],
        json!({"listChanged": false})
    );
    assert!(result["capabilities"].get("resources").is_some());
    assert!(result["capabilities"].get("prompts").is_none());
    assert_eq!(result["serverInfo"]["name"], "matyan");
    assert_eq!(result["instructions"], spec::instructions());
    c.close().await.unwrap();
}

#[tokio::test]
async fn protocol_revisions_before_2025_06_18_are_not_offered() {
    let p = Project::dir_mode();
    let mut c = Client::start(p.backend(ActorEnv::default()), Default::default());
    let r = c
        .request(
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "old", "version": "1"}
            }),
        )
        .await;
    let v = r["result"]["protocolVersion"].as_str().unwrap().to_string();
    assert!(v.as_str() >= "2025-06-18", "negotiated {v}");
    c.close().await.unwrap();
}

#[tokio::test]
async fn tools_list_has_the_twelve_tools() {
    let p = Project::dir_mode();
    let mut c = p.client("claude-code", "k3m9x2tw").await;
    let r = c.request("tools/list", json!({})).await;
    let tools = r["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "next",
            "get",
            "search",
            "claim",
            "release",
            "create",
            "update",
            "comment",
            "handoff",
            "resume",
            "ask_human",
            "sync"
        ]
    );
    let annotations = |name: &str| {
        tools
            .iter()
            .find(|t| t["name"] == name)
            .unwrap()
            .get("annotations")
            .cloned()
    };
    assert_eq!(annotations("get"), Some(json!({"readOnlyHint": true})));
    assert_eq!(annotations("search"), Some(json!({"readOnlyHint": true})));
    assert_eq!(annotations("resume"), Some(json!({"readOnlyHint": true})));
    assert_eq!(annotations("sync"), Some(json!({"openWorldHint": true})));
    assert_eq!(
        annotations("update"),
        Some(json!({"destructiveHint": true}))
    );
    assert_eq!(annotations("claim"), None);
    for t in tools {
        assert!(t.get("outputSchema").is_none());
        assert_eq!(t["inputSchema"]["additionalProperties"], false);
    }
    c.close().await.unwrap();
}

#[tokio::test]
async fn an_agent_session_through_every_tool() {
    let p = Project::dir_mode();
    let mut c = p.client("claude-code", "k3m9x2tw").await;

    let hlc = create(
        &mut c,
        json!({"title":"HLC generation and clock-skew warning","priority":0,"labels":["core","m1"],
               "description":"Generate HLCs.\n- [ ] generation under the write lock\n- [ ] skew warning\n"}),
    )
    .await;
    let merge = create(
        &mut c,
        json!({"title":"Merge3 test vectors","priority":1,"deps":[hlc]}),
    )
    .await;
    let cli = create(&mut c, json!({"title":"CLI list and show output"})).await;
    let (text, _) = c
        .call(
            "create",
            json!({"title":"Warn on clock skew in matyan status","priority":3,"labels":["core"],"discovered_from":hlc}),
        )
        .await;
    let skew = created_id(&text);
    assert_eq!(
        text,
        format!("created {skew} todo p3 Warn on clock skew in matyan status")
    );

    // next lists ready work, best first; the dependent ticket waits.
    let (text, err) = c.call("next", json!({})).await;
    assert!(!err);
    assert_eq!(
        text,
        format!(
            "ready 3, showing 3:\n{hlc} todo p0 HLC generation and clock-skew warning\n{cli} todo p2 CLI list and show output\n{skew} todo p3 Warn on clock skew in matyan status"
        )
    );

    // next {claim:true}: the claim line and the G-block.
    let (text, _) = c.call("next", json!({"claim": true})).await;
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0],
        format!("claimed {hlc} (status todo->in_progress, lease 30m); 2 more ready")
    );
    assert_eq!(
        lines[1],
        format!("{hlc} in_progress p0 [held:me] HLC generation and clock-skew warning")
    );
    assert!(
        lines[2].starts_with("type=task labels=core,m1 lease=30m rev="),
        "{text}"
    );
    assert!(lines[2].ends_with(" by=me"), "{text}");
    assert_eq!(
        &lines[3..],
        [
            "--- description",
            "Generate HLCs.",
            "- [ ] generation under the write lock",
            "- [ ] skew warning"
        ]
    );

    // claim and release.
    let (text, _) = c.call("claim", json!({"id": cli})).await;
    assert_eq!(
        text,
        format!("claimed {cli} (status todo->in_progress, lease 30m)")
    );
    let (text, _) = c.call("claim", json!({"id": cli, "lease_s": 3600})).await;
    assert_eq!(text, format!("renewed {cli} (lease 1h00m)"));
    let (text, _) = c.call("release", json!({"id": cli})).await;
    assert_eq!(text, format!("released {cli} (status in_progress->todo)"));

    // update: a label and a description edit.
    let (text, _) = c
        .call(
            "update",
            json!({"id": hlc, "labels": ["+clock"], "status": "review",
                   "description_edits": [{"old": "- [ ] generation under the write lock", "new": "- [x] generation under the write lock"}]}),
        )
        .await;
    assert!(text.starts_with(&format!("updated {hlc}: ")), "{text}");
    assert!(text.contains("status in_progress->review"), "{text}");
    assert!(text.contains("labels +clock"), "{text}");

    // comment, handoff.
    let (text, _) = c
        .call(
            "comment",
            json!({"id": hlc, "body": "Generation done; skew warning next.", "kind": "worklog"}),
        )
        .await;
    assert_eq!(text, format!("noted {hlc} (worklog)"));
    let (text, _) = c
        .call(
            "handoff",
            json!({"id": hlc, "body": "Done: generation under the lock, tests.\nNext: skew warning in doctor.\nFiles: crates/matyan-core/src/hlc.rs", "release": true}),
        )
        .await;
    assert_eq!(
        text,
        format!("handoff saved on {hlc}; released (status stays review)")
    );

    // get shows the handoff and the newer work log.
    let (text, _) = c.call("get", json!({"id": hlc})).await;
    assert!(
        text.starts_with(&format!(
            "{hlc} review p0 HLC generation and clock-skew warning\n"
        )),
        "{text}"
    );
    assert!(
        text.contains("\n- [x] generation under the write lock\n"),
        "{text}"
    );
    assert!(text.contains("\n--- handoff by me "), "{text}");

    // search.
    let (text, _) = c.call("search", json!({"query": "merge"})).await;
    assert_eq!(
        text,
        format!("1 of 1 for \"merge\":\n{merge} todo p1 [wait:{hlc}] Merge3 test vectors")
    );
    let (text, _) = c.call("search", json!({"limit": 2})).await;
    assert!(text.starts_with("2 of 4:\n"), "{text}");
    assert!(text.ends_with("\nmore: offset 2"), "{text}");

    // ask_human, resume, sync.
    let (text, _) = c
        .call(
            "ask_human",
            json!({"question": "Should matyan status warn about clock skew, or only matyan doctor?", "options": ["status and doctor", "doctor only"], "ticket": skew}),
        )
        .await;
    assert!(text.starts_with("asked q-"), "{text}");
    assert!(
        text.ends_with(" (in the human's inbox); you get a notice when it is answered"),
        "{text}"
    );
    let (text, _) = c.call("resume", json!({"model": "claude-opus-5-5"})).await;
    assert!(
        text.starts_with(&format!(
            "you: {ME} (model claude-opus-5-5); project matyan (mt), trusted\nheld 2:\n"
        )),
        "{text}"
    );
    assert!(text.contains("\n  --- handoff by me "), "{text}");
    assert!(text.contains("\nasks 1:\nq-"), "{text}");
    let (text, _) = c.call("sync", json!({})).await;
    assert_eq!(text, "sync: not available for dir: data; nothing to do");

    // Every change carries this session's actor, with the model from resume after it.
    c.call("comment", json!({"id": merge, "body": "after resume"}))
        .await;
    c.close().await.unwrap();
    let mut human = p.human();
    let t = human.ticket(&merge).unwrap();
    assert_eq!(t.notes.last().unwrap().actor, ME);
}

#[tokio::test]
async fn reads_are_byte_identical_to_the_cli_twins() {
    // The CLI's `--compact` prints `compact::<tool>(View::new(actor, now), &result)` for the
    // engine call of its twin; the server must answer exactly that.
    let p = Project::dir_mode();
    let mut c = p.client("claude-code", "k3m9x2tw").await;
    let a = create(
        &mut c,
        json!({"title": "First", "priority": 1, "labels": ["core"], "description": "Text\n"}),
    )
    .await;
    create(&mut c, json!({"title": "Second merge task", "deps": [a]})).await;
    c.call("claim", json!({"id": a})).await;
    c.call("comment", json!({"id": a, "body": "a note"})).await;

    let mut twin = p.agent("claude-code", "k3m9x2tw");
    let view = View::new(twin.actor_id(), twin.now_ms());

    let (got, _) = c.call("get", json!({"id": a})).await;
    let t = twin.ticket(&a).unwrap();
    assert_eq!(got, compact::g_block(&view, &t));

    let (got, _) = c.call("get", json!({"id": a, "detail": "full"})).await;
    assert_eq!(got, compact::g_block(&view.clone().full(true), &t));

    let (got, _) = c.call("next", json!({})).await;
    let r = twin.next(&NextQuery::default()).unwrap();
    assert_eq!(got, compact::next(&view, &r));

    let (got, _) = c.call("search", json!({"query": "merge"})).await;
    let r = twin
        .search(&SearchQuery {
            text: Some("merge".into()),
            filter: ListFilter {
                limit: Some(20),
                ..ListFilter::default()
            },
        })
        .unwrap();
    assert_eq!(got, compact::search(&view, &r, Some("merge"), 0));
    c.close().await.unwrap();
}

#[tokio::test]
async fn notices_from_the_human() {
    let p = Project::dir_mode();
    let mut c = p.client("claude-code", "k3m9x2tw").await;
    let t = create(&mut c, json!({"title": "HLC generation"})).await;
    let other = create(&mut c, json!({"title": "Status warning"})).await;
    c.call("claim", json!({"id": t})).await;
    let (text, _) = c
        .call("ask_human", json!({"question": "Status or doctor?", "options": ["status and doctor", "doctor only"], "ticket": other}))
        .await;
    let q = text.split(' ').nth(1).unwrap().to_string();

    // The human blocks the held ticket, comments, and answers the ask.
    let mut human = p.human();
    human
        .update(&UpdateRequest {
            id: t.clone(),
            status: Some("blocked".into()),
            ..UpdateRequest::default()
        })
        .unwrap();
    human
        .comment(&t, "Wait for the index schema first.", None)
        .unwrap();
    human
        .answer(&AnswerRequest {
            ask: q.clone(),
            text: Some("doctor only".into()),
            option: None,
        })
        .unwrap();

    let (text, _) = c.call("next", json!({})).await;
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0],
        format!(
            "! changed {t} by {HUMAN}: status in_progress->blocked; comment \"Wait for the index schema first.\""
        )
    );
    assert_eq!(
        lines[1],
        format!("! answered {q} {other} by {HUMAN}: \"doctor only\"")
    );
    assert!(!lines[2].starts_with('!'), "{text}");
    // Delivered once.
    let (text, _) = c.call("next", json!({})).await;
    assert!(!text.starts_with('!'), "{text}");

    // The human takes the claim over.
    human
        .claim(&ClaimRequest {
            id: t.clone(),
            takeover: true,
            ..ClaimRequest::default()
        })
        .unwrap();
    let (text, _) = c.call("search", json!({"held": "me"})).await;
    assert_eq!(
        text,
        format!(
            "! claim_lost {t}: {HUMAN} took it over. Stop working on it; your notes and changes are kept.\n0 of 0:"
        )
    );
    c.close().await.unwrap();
}

#[tokio::test]
async fn a_stale_guard_answers_with_the_current_ticket() {
    let p = Project::dir_mode();
    let mut c = p.client("claude-code", "k3m9x2tw").await;
    let t = create(&mut c, json!({"title": "HLC generation", "priority": 0})).await;
    let (text, _) = c.call("claim", json!({"id": t})).await;
    assert!(text.starts_with("claimed"), "{text}");
    let (text, _) = c.call("get", json!({"id": t})).await;
    let rev = text
        .split_whitespace()
        .find_map(|w| w.strip_prefix("rev="))
        .unwrap()
        .to_string();
    p.clock.advance(1000);
    let mut human = p.human();
    human
        .update(&UpdateRequest {
            id: t.clone(),
            status: Some("blocked".into()),
            ..UpdateRequest::default()
        })
        .unwrap();
    let (text, err) = c
        .call(
            "update",
            json!({"id": t, "status": "review", "if_rev": rev}),
        )
        .await;
    assert!(err);
    let lines: Vec<&str> = text.lines().collect();
    // The changed notice comes first, then the error and the ticket as it is now.
    assert!(
        lines[0].starts_with(&format!(
            "! changed {t} by {HUMAN}: status in_progress->blocked"
        )),
        "{text}"
    );
    assert_eq!(
        lines[1],
        format!(
            "error E_STALE: {t} changed after rev {rev} by {HUMAN}: status in_progress->blocked"
        )
    );
    assert_eq!(lines[2], format!("{t} blocked p0 [held:me] HLC generation"));
    let (text, _) = c
        .call("claim", json!({"id": t, "if_status": "in_progress"}))
        .await;
    assert!(
        text.starts_with(&format!(
            "error E_STALE: {t} has status blocked, not in_progress\n{t} blocked"
        )),
        "{text}"
    );
    c.close().await.unwrap();
}

#[tokio::test]
async fn untrusted_projects_refuse_writes_and_say_so_once() {
    let p = Project::dir_mode();
    let mut c = p.client("claude-code", "k3m9x2tw").await;
    let t = create(&mut c, json!({"title": "HLC generation"})).await;
    let mut human = p.human();
    human.revoke_trust().unwrap();
    let dir = p.root.display().to_string();

    let (text, err) = c.call("claim", json!({"id": t})).await;
    assert!(err);
    let mut lines = text.lines();
    assert_eq!(
        lines.next().unwrap(),
        format!(
            "! untrusted: project matyan is not trusted on this machine; writes and the project context are disabled. Ask the human to run \"matyan trust\" in {dir}."
        )
    );
    assert!(
        lines.next().unwrap().starts_with("error E_UNTRUSTED: "),
        "{text}"
    );

    // Reads work; the notice is not repeated.
    let (text, err) = c.call("next", json!({})).await;
    assert!(!err, "{text}");
    assert!(text.starts_with("ready 1, showing 1:"), "{text}");
    let (text, _) = c.call("resume", json!({})).await;
    assert!(
        text.contains("context: withheld (project not trusted)"),
        "{text}"
    );
    for (tool, args) in [
        ("next", json!({"claim": true})),
        ("create", json!({"title": "x"})),
        ("update", json!({"id": t, "priority": 1})),
        ("comment", json!({"id": t, "body": "x"})),
        ("handoff", json!({"id": t, "body": "x"})),
        ("ask_human", json!({"question": "q?"})),
    ] {
        let (text, err) = c.call(tool, args).await;
        assert!(err, "{tool}: {text}");
        assert!(text.starts_with("error E_UNTRUSTED: "), "{tool}: {text}");
    }
    let r = c
        .request("resources/read", json!({"uri": "matyan://context"}))
        .await;
    assert_eq!(r["error"]["code"], -32002, "{r}");

    // Once the human trusts it again, writes work without a restart.
    human.trust().unwrap();
    let (text, err) = c.call("claim", json!({"id": t})).await;
    assert!(!err, "{text}");
    assert!(text.starts_with(&format!("claimed {t}")), "{text}");
    c.close().await.unwrap();
}

#[tokio::test]
async fn the_context_resource() {
    let p = Project::dir_mode();
    let mut c = p.client("claude-code", "k3m9x2tw").await;
    let r = c.request("resources/list", json!({})).await;
    assert_eq!(r["result"]["resources"], json!([]), "no context yet");
    let mut human = p.human();
    human
        .config_set("context", json!("Run `cargo test` before every commit."))
        .unwrap();
    let r = c.request("resources/list", json!({})).await;
    let list = r["result"]["resources"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["uri"], "matyan://context");
    assert_eq!(list[0]["name"], "project-context");
    assert_eq!(list[0]["mimeType"], "text/markdown");
    let r = c
        .request("resources/read", json!({"uri": "matyan://context"}))
        .await;
    assert_eq!(
        r["result"]["contents"][0]["text"],
        "Run `cargo test` before every commit."
    );
    let r = c
        .request("resources/read", json!({"uri": "matyan://other"}))
        .await;
    assert_eq!(r["error"]["code"], -32002);
    let (text, _) = c.call("resume", json!({})).await;
    assert!(
        text.ends_with("context (37 chars):\nRun `cargo test` before every commit."),
        "{text}"
    );
    c.close().await.unwrap();
}

#[tokio::test]
async fn no_project_fails_every_tool_until_there_is_one() {
    let p = Project::empty();
    let mut c = p.client("claude-code", "k3m9x2tw").await;
    for tool in ["next", "search", "resume", "sync"] {
        let (text, err) = c.call(tool, json!({})).await;
        assert!(err, "{tool}");
        assert!(text.starts_with("error E_NO_PROJECT: "), "{tool}: {text}");
    }
    let r = c.request("resources/list", json!({})).await;
    assert_eq!(r["result"]["resources"], json!([]));
    // The human runs `matyan init`: the server finds the project on the next call.
    p.init();
    let (text, err) = c.call("next", json!({})).await;
    assert!(!err, "{text}");
    assert!(text.starts_with("ready 0"), "{text}");
    c.close().await.unwrap();
}

#[tokio::test]
async fn argument_errors_and_protocol_faults() {
    let p = Project::dir_mode();
    let mut c = p.client("claude-code", "k3m9x2tw").await;
    // Out of range or contradictory: a tool error, E_ARG.
    let (text, err) = c.call("next", json!({"limit": 0})).await;
    assert!(err);
    assert_eq!(text, "error E_ARG: limit must be from 1 to 20, not 0");
    let (text, _) = c.call("update", json!({"id": "mt-9a1cd"})).await;
    assert_eq!(
        text,
        "error E_ARG: nothing to change: give a field to change or resolve"
    );
    let (text, _) = c
        .call(
            "comment",
            json!({"id": "mt-9a1cd", "body": "x", "kind": "handoff"}),
        )
        .await;
    assert_eq!(
        text,
        "error E_ARG: kind handoff is written by the handoff tool; call handoff"
    );
    let (text, err) = c.call("get", json!({"id": "mt-zzzz"})).await;
    assert!(err);
    assert!(text.starts_with("error E_NOT_FOUND: "), "{text}");

    // Not matching the input schema, or an unknown tool: a JSON-RPC error.
    for params in [
        json!({"name": "next", "arguments": {"limt": 3}}),
        json!({"name": "get", "arguments": {}}),
        json!({"name": "next", "arguments": {"limit": "three"}}),
        json!({"name": "delete"}),
    ] {
        let r = c.request("tools/call", params.clone()).await;
        assert_eq!(r["error"]["code"], -32602, "{params}: {r}");
    }
    // An unknown method is a protocol fault too.
    let r = c.request("tickets/list", json!({})).await;
    assert_eq!(r["error"]["code"], -32601, "{r}");
    // A malformed line doesn't stop the server (rmcp drops a line it can't parse).
    c.send_raw("{\"jsonrpc\":\"2.0\",\"id\":99,\"method\":")
        .await;
    let (text, err) = c.call("next", json!({})).await;
    assert!(!err, "{text}");
    c.close().await.unwrap();
}

#[tokio::test]
async fn identity_from_the_environment_and_the_client() {
    let p = Project::dir_mode();
    let env = ActorEnv {
        agent: Some("codex".into()),
        session: Some("wt-1".into()),
        model: Some("gpt-x".into()),
        ..ActorEnv::default()
    };
    let mut c = Client::start(p.backend(env), Default::default());
    c.initialize("claude-code").await;
    let (text, _) = c.call("resume", json!({"model": "claude-opus-5-5"})).await;
    assert!(
        text.starts_with("you: laptop/codex#wt-1 (model gpt-x); project matyan (mt), trusted\nheld 0 (call next for work)"),
        "{text}"
    );
    c.close().await.unwrap();

    // Without the environment: clientInfo.name, cleaned, and a random session of 8 characters.
    let mut c = Client::start(p.backend(ActorEnv::default()), Default::default());
    c.initialize("my/agent").await;
    let (text, _) = c.call("resume", json!({})).await;
    let actor = text
        .strip_prefix("you: ")
        .and_then(|r| r.split(';').next())
        .unwrap();
    let (prefix, session) = actor.split_once('#').unwrap();
    assert_eq!(prefix, "laptop/my-agent");
    assert_eq!(session.len(), 8, "{actor}");
    // The same session for every call of the process.
    let (again, _) = c.call("resume", json!({})).await;
    assert!(again.starts_with(&format!("you: {actor};")), "{again}");
    c.close().await.unwrap();
}

#[tokio::test]
async fn a_description_written_from_an_old_base_merges() {
    let p = Project::dir_mode();
    let mut c = p.client("claude-code", "k3m9x2tw").await;
    let t = create(
        &mut c,
        json!({"title": "Doc", "description": "one\ntwo\nthree\n"}),
    )
    .await;
    c.call("get", json!({"id": t})).await;
    // The human edits the first line meanwhile.
    let mut human = p.human();
    human
        .update(&UpdateRequest {
            id: t.clone(),
            description: Some(matyan_engine::ops::DescriptionEdit::Replace {
                text: "ONE\ntwo\nthree\n".into(),
                base: None,
            }),
            ..UpdateRequest::default()
        })
        .unwrap();
    // The agent replaces the whole text from what it read: the human's edit survives.
    let (text, err) = c
        .call(
            "update",
            json!({"id": t, "description": "one\ntwo\nTHREE\n"}),
        )
        .await;
    assert!(!err, "{text}");
    let full = human.ticket(&t).unwrap();
    assert_eq!(full.description, "ONE\ntwo\nTHREE\n");
    c.close().await.unwrap();
}

#[tokio::test]
async fn stdin_closing_ends_the_server_and_keeps_the_claims() {
    let p = Project::dir_mode();
    let mut c = p.client("claude-code", "k3m9x2tw").await;
    let t = create(&mut c, json!({"title": "Held"})).await;
    c.call("claim", json!({"id": t})).await;
    c.close().await.unwrap();
    let mut human: Engine = p.human();
    let ticket = human.ticket(&t).unwrap().ticket;
    assert_eq!(ticket.claim.unwrap().actor, ME);
}

#[tokio::test]
async fn calls_are_handled_in_arrival_order() {
    let p = Project::dir_mode();
    let mut c = p.client("claude-code", "k3m9x2tw").await;
    let t = create(&mut c, json!({"title": "Ordered"})).await;
    for i in 0..5 {
        c.send(&json!({"jsonrpc":"2.0","id":100 + i,"method":"tools/call",
                       "params":{"name":"comment","arguments":{"id":t,"body":format!("n{i}")}}}))
            .await;
    }
    let mut seen = 0;
    while seen < 5 {
        if c.recv().await.get("id").is_some() {
            seen += 1;
        }
    }
    c.close().await.unwrap();
    let mut human = p.human();
    let bodies: Vec<String> = human
        .ticket(&t)
        .unwrap()
        .notes
        .iter()
        .map(|n| n.body.clone())
        .collect();
    assert_eq!(bodies, ["n0", "n1", "n2", "n3", "n4"]);
}
