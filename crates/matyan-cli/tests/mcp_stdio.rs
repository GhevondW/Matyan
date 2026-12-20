//! The real `matyan mcp` binary over stdio (mcp.md section 1): newline-delimited JSON-RPC,
//! `initialize`, `tools/list`, tool calls, protocol faults, and a `get` byte for byte equal to
//! `matyan show --compact` for the same actor (cli.md section 7). Then 8 processes race to
//! claim one ticket through the CLI: exactly one wins.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::{Arc, Barrier};

use common::*;
use serde_json::{Value, json};

const AGENT: &str = "claude-code";
const SESSION: &str = "k3m9x2tw";

/// A running `matyan mcp`.
struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Server {
    fn start(m: &Machine) -> Server {
        let mut cmd = m.agent_cmd(AGENT, SESSION, &["mcp"]);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().expect("matyan mcp starts");
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Server {
            child,
            stdin,
            stdout,
            next_id: 1,
        }
    }

    fn send_line(&mut self, line: &str) {
        let w = self.stdin.as_mut().unwrap();
        w.write_all(line.as_bytes()).unwrap();
        w.write_all(b"\n").unwrap();
        w.flush().unwrap();
    }

    fn recv(&mut self) -> Value {
        let mut line = String::new();
        let n = self.stdout.read_line(&mut line).unwrap();
        assert!(n > 0, "the server closed stdout");
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("not JSON ({e}): {line}"))
    }

    /// A request and its response (the server sends nothing else unasked).
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send_line(
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string(),
        );
        let v = self.recv();
        assert_eq!(v["id"], id, "{v}");
        v
    }

    /// A tool call: its text and whether it is an error result.
    fn call(&mut self, tool: &str, arguments: Value) -> (String, bool) {
        let v = self.request("tools/call", json!({"name": tool, "arguments": arguments}));
        let r = &v["result"];
        let content = r["content"].as_array().unwrap_or_else(|| panic!("{v}"));
        assert_eq!(content.len(), 1, "one text block: {v}");
        assert_eq!(content[0]["type"], "text");
        assert!(r.get("structuredContent").is_none(), "{v}");
        (
            content[0]["text"].as_str().unwrap().to_string(),
            r["isError"] == true,
        )
    }

    /// Closes stdin and waits: the server exits on its own.
    fn finish(mut self) -> std::process::ExitStatus {
        drop(self.stdin.take());
        self.child.wait().unwrap()
    }
}

#[test]
fn matyan_mcp_over_stdio() {
    let w = World::new();
    let m = w.laptop();
    let id = m.create("HLC generation and clock-skew warning", &["-p", "0"]);
    m.ok(&[
        "update",
        &id,
        "--desc",
        "Generate HLCs under the write lock.\n",
    ]);
    m.ok(&["comment", &id, "Start with the parser."]);

    let mut s = Server::start(&m);
    let init = s.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "some-client", "version": "1"}}),
    );
    let r = &init["result"];
    assert_eq!(r["protocolVersion"], "2025-06-18", "{init}");
    assert_eq!(r["serverInfo"]["name"], "matyan");
    assert!(r["capabilities"]["tools"].is_object(), "{init}");
    assert!(r["capabilities"]["resources"].is_object(), "{init}");
    assert!(
        r["instructions"]
            .as_str()
            .unwrap()
            .starts_with("Matyan is this project's")
    );
    s.send_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);

    let list = s.request("tools/list", json!({}));
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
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

    // Tools: next, claim, get; the actor is MATYAN_AGENT with the session of MATYAN_SESSION.
    let (text, err) = s.call("next", json!({}));
    assert!(!err, "{text}");
    assert_eq!(
        text,
        format!("ready 1, showing 1:\n{id} todo p0 HLC generation and clock-skew warning")
    );
    let (text, err) = s.call("claim", json!({"id": id}));
    assert!(!err, "{text}");
    assert_eq!(
        text,
        format!("claimed {id} (status todo->in_progress, lease 30m)")
    );
    let (get, err) = s.call("get", json!({"id": id}));
    assert!(!err, "{get}");
    assert!(
        get.starts_with(&format!(
            "{id} in_progress p0 [held:me] HLC generation and clock-skew warning\n"
        )),
        "{get}"
    );
    // The CLI twin prints the same bytes for the same actor (plus the final line feed).
    let show = m.agent_ok(AGENT, SESSION, &["show", &id, "--compact"]);
    assert_eq!(show.stdout, format!("{get}\n"));
    let (text, err) = s.call("sync", json!({}));
    assert!(!err, "{text}");
    assert_eq!(text, "sync: not available for dir: data; nothing to do");
    // A tool error is a result with isError, laid out as `error <CODE>: <message>`.
    let (text, err) = s.call("get", json!({"id": "mt-zzzzz"}));
    assert!(err);
    assert!(text.starts_with("error E_NOT_FOUND: "), "{text}");
    // A range rule is an E_ARG tool error...
    let (text, err) = s.call("next", json!({"limit": 0}));
    assert!(err, "{text}");
    assert!(text.starts_with("error E_ARG: "), "{text}");

    // ...while arguments that don't parse into the schema are JSON-RPC -32602, as is an
    // unknown tool; an unknown method is -32601; a line that is not JSON is dropped.
    let v = s.request(
        "tools/call",
        json!({"name": "next", "arguments": {"limit": "three"}}),
    );
    assert_eq!(v["error"]["code"], -32602, "{v}");
    let v = s.request("tools/call", json!({"name": "frobnicate", "arguments": {}}));
    assert_eq!(v["error"]["code"], -32602, "{v}");
    let v = s.request("no/such/method", json!({}));
    assert_eq!(v["error"]["code"], -32601, "{v}");
    s.send_line("this is not JSON");
    let (text, err) = s.call("release", json!({"id": id}));
    assert!(!err, "{text}");
    assert_eq!(text, format!("released {id} (status in_progress->todo)"));

    // stdin closes: the server exits by itself.
    let status = s.finish();
    assert!(status.success(), "{status:?}");
}

#[test]
fn eight_processes_race_for_one_claim_and_exactly_one_wins() {
    let w = World::new();
    let m = Arc::new(w.laptop());
    let id = m.create("The contested ticket", &[]);
    let start = Arc::new(Barrier::new(8));
    let racers: Vec<_> = (0..8)
        .map(|i| {
            let (m, id, start) = (Arc::clone(&m), id.clone(), Arc::clone(&start));
            std::thread::spawn(move || {
                let cmd = m.agent_cmd(
                    &format!("agent{i}"),
                    &format!("s{i}"),
                    &["claim", &id, "--json"],
                );
                // All 8 processes start at once.
                start.wait();
                output(cmd)
            })
        })
        .collect();
    let outs: Vec<Out> = racers.into_iter().map(|t| t.join().unwrap()).collect();
    let winners: Vec<&Out> = outs.iter().filter(|o| o.code == 0).collect();
    assert_eq!(winners.len(), 1, "exactly one winner: {:?}", codes(&outs));
    for o in outs.iter().filter(|o| o.code != 0) {
        assert_eq!(o.code, 4, "{}{}", o.stdout, o.stderr);
        assert_eq!(o.json()["error"]["code"], "E_CLAIMED", "{}", o.stdout);
    }
    let winner = winners[0].json();
    let holder = winner["ticket"]["claim"]["actor"]
        .as_str()
        .unwrap()
        .to_string();
    // The fold agrees: one claim op was written, by the winner.
    let v = m.json(&["show", &id]);
    assert_eq!(v["ticket"]["claim"]["actor"], holder.as_str());
    assert_eq!(v["ticket"]["status"], "in_progress");
}

fn codes(outs: &[Out]) -> Vec<i32> {
    outs.iter().map(|o| o.code).collect()
}
