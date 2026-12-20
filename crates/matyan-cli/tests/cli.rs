//! The `matyan` binary: text and `--json` output, exit codes, the agent environment, trust,
//! editors, and several processes at once.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_matyan");

struct T {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    dir: PathBuf,
}

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Out {
    fn json(&self) -> Value {
        serde_json::from_str(&self.stdout)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {}\n{}", self.stdout, self.stderr))
    }
}

/// An empty git config file, for `GIT_CONFIG_GLOBAL` (portable, unlike `/dev/null`).
fn empty_gitconfig() -> PathBuf {
    let p = std::env::temp_dir().join(format!("matyan-cli-test-gitconfig-{}", std::process::id()));
    if !p.exists() {
        std::fs::write(&p, "").unwrap();
    }
    p
}

/// A portable `cp -R`.
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

fn base_cmd(home: &Path, dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(BIN);
    c.args(args)
        .current_dir(dir)
        .env("MATYAN_HOME", home)
        .env("MATYAN_MACHINE", "laptop")
        .env("MATYAN_HUMAN", "alice")
        .env("GIT_CONFIG_GLOBAL", empty_gitconfig())
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .env_remove("CLAUDECODE")
        .env_remove("MATYAN_AGENT")
        .env_remove("MATYAN_SESSION")
        .env_remove("MATYAN_MODEL")
        .env_remove("MATYAN_MANIFEST")
        .env_remove("NO_COLOR")
        .stdin(Stdio::null());
    c
}

fn output(mut c: Command) -> Out {
    let o = c.output().expect("matyan runs");
    Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

impl T {
    fn new() -> T {
        let tmp = tempfile::tempdir().unwrap();
        let base = canonical(tmp.path());
        let dir = base.join("proj");
        std::fs::create_dir_all(&dir).unwrap();
        T {
            home: base.join("home"),
            dir,
            _tmp: tmp,
        }
    }

    /// A dir-mode project.
    fn init() -> T {
        let t = T::new();
        let o = t.run(&[
            "init",
            "--data",
            "dir:.matyan-data",
            "--prefix",
            "mt",
            "--project",
            "demo",
        ]);
        assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
        t
    }

    fn cmd(&self, args: &[&str]) -> Command {
        base_cmd(&self.home, &self.dir, args)
    }

    fn run(&self, args: &[&str]) -> Out {
        output(self.cmd(args))
    }

    fn ok(&self, args: &[&str]) -> Out {
        let o = self.run(args);
        assert_eq!(o.code, 0, "matyan {args:?}:\n{}\n{}", o.stdout, o.stderr);
        o
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut a = args.to_vec();
        a.push("--json");
        let o = self.run(&a);
        let v = o.json();
        assert_eq!(v["ok"], true, "matyan {args:?}: {}", o.stdout);
        v
    }

    fn agent(&self, name: &str, session: &str, args: &[&str]) -> Out {
        let mut c = self.cmd(args);
        c.env("MATYAN_AGENT", name).env("MATYAN_SESSION", session);
        output(c)
    }

    fn create(&self, title: &str) -> String {
        self.ok(&["create", title, "-q"]).stdout.trim().to_string()
    }
}

#[test]
fn init_create_show_list_in_text_and_json() {
    let t = T::new();
    let o = t.ok(&[
        "init",
        "--data",
        "dir:.matyan-data",
        "--prefix",
        "mt",
        "--project",
        "demo",
    ]);
    assert!(
        o.stdout
            .starts_with("initialized project demo (prefix mt)\n"),
        "{}",
        o.stdout
    );
    assert!(o.stdout.contains("trusted   yes (created on this machine)"));
    assert!(t.dir.join(".matyan.toml").exists());
    // A second init: E_EXISTS, exit 4.
    let o = t.run(&["init", "--data", "dir:x"]);
    assert_eq!(o.code, 4);
    assert!(o.stderr.contains("already exists"), "{}", o.stderr);

    let o = t.ok(&["create", "Warn on clock skew", "-p", "3", "-l", "core"]);
    let line = o.stdout.trim();
    assert!(line.starts_with("created mt-"), "{line}");
    assert!(line.ends_with("  Warn on clock skew"), "{line}");
    let id = line.split_whitespace().nth(1).unwrap().to_string();

    let v = t.json(&["create", "Second", "--dep", &id, "-d", "Body"]);
    assert_eq!(v["notices"], serde_json::json!([]));
    assert!(v["write"]["change"].as_str().unwrap().len() == 32);
    assert_eq!(v["ticket"]["deps"][0], id.as_str());
    assert_eq!(v["ticket"]["waiting_on"][0], id.as_str());
    let second = v["ticket"]["id"].as_str().unwrap().to_string();

    let o = t.ok(&["list"]);
    let lines: Vec<&str> = o.stdout.lines().collect();
    assert!(lines[0].starts_with("ID "), "{}", o.stdout);
    assert!(lines[0].contains("STATUS") && lines[0].ends_with("TITLE"));
    assert!(o.stdout.contains(&id));
    assert!(o.stdout.contains("2 tickets"));
    let list = t.json(&["list"]);
    assert_eq!(list["total"], 2);
    assert_eq!(list["hidden"]["done"], 0);
    assert_eq!(list["tickets"].as_array().unwrap().len(), 2);

    let o = t.ok(&["show", &second]);
    assert!(
        o.stdout.starts_with(&format!("{second}  Second\n")),
        "{}",
        o.stdout
    );
    assert!(o.stdout.contains("\nDescription\n  Body\n"), "{}", o.stdout);
    let v = t.json(&["get", &second]);
    assert_eq!(v["ticket"]["description"], "Body");
    for k in ["desc_head", "notes", "conflicts", "asks", "rev"] {
        assert!(v["ticket"].get(k).is_some(), "{k}");
    }
    // The short ID forms work.
    let short = id.split_once('-').unwrap().1;
    t.ok(&["show", short]);

    // Exit codes.
    let o = t.run(&["show", "mt-zzzzz"]);
    assert_eq!(o.code, 3, "{}", o.stderr);
    let v = t.run(&["show", "mt-zzzzz", "--json"]).json();
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], "E_NOT_FOUND");
    let o = t.run(&["create", "x", "-p", "9"]);
    assert_eq!(o.code, 2);
    let v = t.run(&["list", "--bogus", "--json"]).json();
    assert_eq!(v["error"]["code"], "E_ARG");
    let elsewhere = tempfile::tempdir().unwrap();
    let o = output(base_cmd(&t.home, elsewhere.path(), &["list"]));
    assert_eq!(o.code, 9, "{}", o.stderr);
    // The TUI needs a terminal (cli.md 6.25); the tests run without one.
    let o = t.run(&["ui"]);
    assert_eq!(o.code, 2);
    assert!(o.stderr.contains("needs a terminal"), "{}", o.stderr);
}

#[test]
fn every_m1_command_in_json() {
    let t = T::init();
    let a = t.create("Alpha");
    let b = t.create("Beta");
    let v = t.json(&[
        "update",
        &a,
        "-s",
        "in_progress",
        "--add-label",
        "core",
        "--set",
        "estimate=3",
        "--append",
        "More text",
    ]);
    assert_eq!(
        v["write"]["items"],
        serde_json::json!([
            "status todo->in_progress",
            "estimate null->3",
            "labels +core",
            "description appended"
        ])
    );
    let rev = v["write"]["rev"].as_str().unwrap().to_string();
    let v = t.json(&["update", &a, "--replace", "More", "Less"]);
    assert_eq!(v["write"]["items"][0], "description 1 edit");
    let o = t.ok(&["update", &a, "-p", "1"]);
    assert_eq!(o.stdout.trim(), format!("updated {a}: priority 2->1"));
    let v = t.json(&["comment", &a, "A note", "--kind", "worklog"]);
    assert_eq!(v["write"]["ticket"], a.as_str());
    let o = t.ok(&["comment", &a, "Plain"]);
    assert_eq!(o.stdout.trim(), format!("noted {a} (comment)"));

    // Guards: an old rev from another actor's view is stale.
    let o = t.agent(
        "claude-code",
        "s1",
        &["update", &a, "-s", "review", "--if-rev", &rev, "--json"],
    );
    assert_eq!(o.code, 4, "{}", o.stdout);
    let v = o.json();
    assert_eq!(v["error"]["code"], "E_STALE");
    assert_eq!(v["current"]["id"], a.as_str());

    let o = t.ok(&["claim", &b]);
    assert_eq!(
        o.stdout.trim(),
        format!("claimed {b} (status todo->in_progress, lease 30m)")
    );
    let o = t.ok(&["release", &b]);
    assert_eq!(
        o.stdout.trim(),
        format!("released {b} (status in_progress->todo)")
    );
    let v = t.json(&["next"]);
    assert_eq!(v["ready"], 1);
    assert_eq!(v["tickets"][0]["id"], b.as_str());
    let v = t.json(&["next", "--claim"]);
    assert_eq!(v["ticket"]["id"], b.as_str());
    assert!(v["write"]["change"].is_string());
    let o = t.ok(&["handoff", &b, "Done: x\nNext: y", "--release"]);
    assert_eq!(
        o.stdout.trim(),
        format!("handoff saved on {b}; released (status in_progress->todo)")
    );

    let v = t.json(&["search", "alpha"]);
    assert_eq!(v["total"], 1);
    assert_eq!(v["tickets"][0]["id"], a.as_str());
    assert!(v["snippets"][&a].as_str().unwrap().contains("[Alpha]"));

    let v = t.json(&[
        "ask",
        "Which way?",
        "-o",
        "left",
        "-o",
        "right",
        "--ticket",
        &a,
    ]);
    let q = v["ask"]["short"].as_str().unwrap().to_string();
    let v = t.json(&["inbox"]);
    assert_eq!(v["asks"][0]["short"], q.as_str());
    let o = t.ok(&["answer", &q, "--option", "2"]);
    assert_eq!(o.stdout.trim(), format!("answered {q}: right"));
    let v = t.json(&["inbox"]);
    assert!(v["asks"].as_array().unwrap().is_empty());
    let v = t.json(&["conflicts", "--all"]);
    assert_eq!(v["conflicts"], serde_json::json!([]));

    // config
    t.ok(&["config", "set", "lease_s", "900"]);
    let o = t.ok(&["config", "get", "lease_s"]);
    assert_eq!(o.stdout.trim(), "900");
    let v = t.json(&["config", "get", "default_status"]);
    assert_eq!(v["value"], "todo");
    assert_eq!(v["default"], true);
    let ctx_file = t.dir.join("ctx.md");
    std::fs::write(&ctx_file, "Run the tests.\n").unwrap();
    t.ok(&[
        "config",
        "set",
        "context",
        "--file",
        ctx_file.to_str().unwrap(),
    ]);
    assert_eq!(
        t.ok(&["config", "get", "context"]).stdout,
        "Run the tests.\n"
    );
    let o = t.ok(&["config", "list"]);
    assert!(o.stdout.contains("lease_s = 900\n"), "{}", o.stdout);
    assert!(o.stdout.contains("default_status = \"todo\" (default)"));
    assert_eq!(t.run(&["config", "set", "lease_s", "5"]).code, 2);
    // --machine
    t.ok(&["config", "--machine", "set", "lock.timeout_s", "12"]);
    assert_eq!(
        t.ok(&["config", "--machine", "get", "lock.timeout_s"])
            .stdout
            .trim(),
        "12"
    );
    t.ok(&["config", "--machine", "set", "human", "carol"]);
    let v = t.json(&["config", "--machine", "list"]);
    assert_eq!(v["config"]["human"], "carol");
    assert_eq!(v["config"]["lock"], Value::Null);
    t.ok(&["config", "--machine", "set", "human", "null"]);

    // resume and prime as an agent
    let o = t.agent("claude-code", "s9", &["claim", &a]);
    assert_eq!(o.code, 0, "{}", o.stdout);
    let o = t.agent("claude-code", "s9", &["resume"]);
    assert!(
        o.stdout
            .starts_with("you: laptop/claude-code#s9; project demo (mt), trusted\n"),
        "{}",
        o.stdout
    );
    assert!(o.stdout.contains("held 1:"));
    // The count is of the trimmed context (mcp.md 5.10).
    assert!(
        o.stdout.contains("context (14 chars):\nRun the tests."),
        "{}",
        o.stdout
    );
    let o = t.agent("claude-code", "s9", &["prime"]);
    assert!(
        o.stdout
            .starts_with("matyan: project demo (mt), trusted; you are laptop/claude-code#s9\n"),
        "{}",
        o.stdout
    );
    assert!(o.stdout.chars().count() <= 2400);
    assert!(o.stdout.contains("\nworkflow: matyan next --claim"));
    let o = t.agent("claude-code", "s9", &["prime", "--json"]);
    let v = o.json();
    assert_eq!(v["held"][0]["ticket"]["id"], a.as_str());

    // views and doctor
    let v = t.json(&["views"]);
    let path = v["path"].as_str().unwrap().to_string();
    assert!(Path::new(&path).join(format!("{a}.md")).exists());
    let v = t.json(&["views", "regen"]);
    assert_eq!(v["written"], 0);
    let o = t.ok(&["doctor"]);
    assert!(o.stdout.starts_with("ok    manifest"), "{}", o.stdout);
    let v = t.json(&["doctor"]);
    assert_eq!(v["checks"].as_array().unwrap().len(), 10);

    // delete and restore
    t.ok(&["update", &b, "--delete"]);
    assert_eq!(t.json(&["list"])["hidden"]["deleted"], 1);
    t.ok(&["update", &b, "--restore"]);
}

#[test]
fn the_agent_environment_and_human_only() {
    let t = T::init();
    t.ok(&["config", "set", "human_only", "[\"done\"]"]);
    let id = t.create("Needs a human");
    // An agent: compact output by default.
    let o = t.agent("claude-code", "s1", &["show", &id]);
    assert_eq!(o.code, 0);
    assert!(
        o.stdout
            .starts_with(&format!("{id} todo p2 Needs a human\ntype=task rev=")),
        "{}",
        o.stdout
    );
    let o = t.agent("claude-code", "s1", &["update", &id, "-s", "done"]);
    assert_eq!(o.code, 4);
    assert!(o.stdout.contains("error E_HUMAN_ONLY:"), "{}", o.stdout);
    assert!(o.stdout.contains("! agent_env:"), "{}", o.stdout);
    let v = t
        .agent(
            "claude-code",
            "s1",
            &["update", &id, "-s", "done", "--json"],
        )
        .json();
    assert_eq!(v["error"]["code"], "E_HUMAN_ONLY");
    assert_eq!(v["notices"][0]["kind"], "agent_env");
    // CLAUDECODE=1 alone makes the agent claude-code.
    let mut c = t.cmd(&["claim", &id, "--json"]);
    c.env("CLAUDECODE", "1");
    let v = output(c).json();
    assert_eq!(v["ticket"]["claim"]["actor"], "laptop/claude-code");
    // Agents can't change well-known settings; the human can set done.
    assert_eq!(
        t.agent("x", "s", &["config", "set", "lease_s", "600"]).code,
        4
    );
    t.ok(&["update", &id, "-s", "done"]);
}

#[test]
fn untrusted_projects_read_but_do_not_write() {
    let t = T::init();
    let id = t.create("In the original");
    let copy = t.dir.parent().unwrap().join("copy");
    copy_dir(&t.dir, &copy);
    let run = |args: &[&str]| output(base_cmd(&t.home, &copy, args));
    let o = run(&["show", &id]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let o = run(&["comment", &id, "nope"]);
    assert_eq!(o.code, 5, "{}", o.stderr);
    assert!(o.stderr.contains("matyan trust"), "{}", o.stderr);
    // trust without --yes and without a terminal needs confirmation.
    assert_eq!(run(&["trust", "--json"]).code, 2);
    let v = run(&["trust", "--yes", "--json"]).json();
    assert_eq!(v["trusted"], true);
    assert_eq!(run(&["comment", &id, "now it works"]).code, 0);
    let v = run(&["trust", "--list", "--json"]).json();
    assert_eq!(v["entries"].as_array().unwrap().len(), 2);
    // --project selects by ID; two manifests with one ID are ambiguous.
    let elsewhere = tempfile::tempdir().unwrap();
    let o = output(base_cmd(
        &t.home,
        elsewhere.path(),
        &["--project", "demo", "list"],
    ));
    assert_eq!(o.code, 3, "{}", o.stderr);
    let v = run(&["trust", "--revoke", "--json"]).json();
    assert_eq!(v["trusted"], false);
    let o = output(base_cmd(
        &t.home,
        elsewhere.path(),
        &["--project", "demo", "list", "--json"],
    ));
    assert_eq!(o.json()["total"], 1);
}

#[test]
fn branch_mode_init_through_the_cli() {
    let t = T::new();
    let git = |args: &[&str]| {
        let o = Command::new("git")
            .args(args)
            .current_dir(&t.dir)
            .env("GIT_CONFIG_GLOBAL", empty_gitconfig())
            .output()
            .unwrap();
        assert!(o.status.success());
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    let v = t.json(&["init", "--prefix", "mt"]);
    assert_eq!(v["data"], "branch:matyan-data");
    assert_eq!(v["adopted"], false);
    assert_eq!(v["remote"], Value::Null);
    let id = t.create("On a branch");
    t.ok(&["comment", &id, "hello"]);
    assert_eq!(git(&["status", "--porcelain"]).trim(), "?? .matyan.toml");
    assert_eq!(
        git(&["log", "--format=%s", "matyan-data"]).trim(),
        "matyan: init project proj"
    );
    let o = t.ok(&["doctor"]);
    assert!(o.stdout.contains("ok    git        git "), "{}", o.stdout);
}

#[test]
fn several_processes_create_and_claim_at_once() {
    let t = T::init();
    let id = t.create("Contested");
    // Six processes create two tickets each and then claim the same one.
    let children: Vec<_> = (0..6)
        .map(|i| {
            let mut c = t.cmd(&["create", &format!("p{i}"), "-q"]);
            c.env("MATYAN_AGENT", format!("agent{i}"))
                .env("MATYAN_SESSION", "s");
            c.stdout(Stdio::piped()).stderr(Stdio::piped());
            c.spawn().unwrap()
        })
        .collect();
    for c in children {
        assert!(c.wait_with_output().unwrap().status.success());
    }
    let claims: Vec<_> = (0..6)
        .map(|i| {
            let mut c = t.cmd(&["claim", &id, "--json"]);
            c.env("MATYAN_AGENT", format!("agent{i}"))
                .env("MATYAN_SESSION", "s");
            c.stdout(Stdio::piped()).stderr(Stdio::piped());
            c.spawn().unwrap()
        })
        .collect();
    let mut codes = Vec::new();
    for c in claims {
        let o = c.wait_with_output().unwrap();
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        codes.push((o.status.code().unwrap(), v["error"]["code"].clone()));
    }
    let wins = codes.iter().filter(|(c, _)| *c == 0).count();
    assert_eq!(wins, 1, "{codes:?}");
    for (c, e) in &codes {
        if *c != 0 {
            assert_eq!(*c, 4);
            assert_eq!(e, "E_CLAIMED");
        }
    }
    let v = t.json(&["list"]);
    assert_eq!(v["total"], 7, "no lost writes");
    let v = t.json(&["doctor"]);
    assert!(
        v["checks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["level"] != "fail"),
        "{v}"
    );
}

#[cfg(unix)]
#[test]
fn the_editor_path() {
    let t = T::init();
    let id = t.create("Edited in vi");
    // An "editor" that rewrites the priority line.
    let script = t.dir.parent().unwrap().join("editor.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\nsed -i.bak 's/^priority: 2$/priority: 0/' \"$1\"\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut c = t.cmd(&["update", &id, "-e"]);
    c.env("EDITOR", &script).env_remove("VISUAL");
    let o = output(c);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(t.json(&["show", &id])["ticket"]["priority"], 0);
    // An editor that changes nothing aborts (exit 11).
    let mut c = t.cmd(&["update", &id, "-e"]);
    c.env("EDITOR", "true").env_remove("VISUAL");
    assert_eq!(output(c).code, 11);
    // A description written in the editor.
    let desc = t.dir.parent().unwrap().join("desc.sh");
    std::fs::write(&desc, "#!/bin/sh\nprintf 'From the editor\\n' > \"$1\"\n").unwrap();
    std::fs::set_permissions(&desc, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut c = t.cmd(&["create", "With a description", "-e", "--json"]);
    c.env("EDITOR", &desc).env_remove("VISUAL");
    let v = output(c).json();
    let new = v["ticket"]["id"].as_str().unwrap();
    assert_eq!(
        t.json(&["show", new])["ticket"]["description"],
        "From the editor\n"
    );
}

#[test]
fn compact_output_matches_the_mcp_line_formats() {
    let t = T::init();
    let id = t.create("Compact");
    let o = t.ok(&["--compact", "claim", &id]);
    assert_eq!(
        o.stdout.trim(),
        format!("claimed {id} (status todo->in_progress, lease 30m)")
    );
    let o = t.ok(&["--compact", "list"]);
    assert_eq!(
        o.stdout.trim(),
        format!("{id} in_progress p2 [held:me] Compact")
    );
    let o = t.ok(&["--compact", "next"]);
    assert!(
        o.stdout.starts_with(&format!("you hold: {id}\n")),
        "{}",
        o.stdout
    );
    let o = t.ok(&["--compact", "search", "compact"]);
    assert_eq!(
        o.stdout,
        format!("1 of 1 for \"compact\":\n{id} in_progress p2 [held:me] Compact\n")
    );
    let o = t.run(&["--compact", "show", "mt-zzzzz"]);
    assert_eq!(o.code, 3);
    assert!(
        o.stdout
            .starts_with("error E_NOT_FOUND: no ticket mt-zzzzz"),
        "{}",
        o.stdout
    );
}

#[test]
fn agent_sessions_get_event_notices_across_invocations() {
    let t = T::init();
    let id = t.create("Watched");
    assert_eq!(t.agent("claude-code", "w1", &["claim", &id]).code, 0);
    t.ok(&["comment", &id, "Wait for the schema first."]);
    let o = t.agent("claude-code", "w1", &["next"]);
    assert!(
        o.stdout.starts_with(&format!(
            "! changed {id} by laptop/alice: comment \"Wait for the schema first.\"\n"
        )),
        "{}",
        o.stdout
    );
    // Delivered once.
    let o = t.agent("claude-code", "w1", &["next"]);
    assert!(!o.stdout.contains("! changed"), "{}", o.stdout);
    // The human takes it over: the session hears of it.
    t.ok(&["claim", &id, "--takeover"]);
    let v = t.agent("claude-code", "w1", &["next", "--json"]).json();
    assert_eq!(v["notices"][0]["kind"], "claim_lost");
    // Another session of the same agent has its own file and no notices.
    let o = t.agent("claude-code", "w2", &["next"]);
    assert!(!o.stdout.contains('!'), "{}", o.stdout);
}

/// `canonicalize` without Windows' `\\?\` verbatim prefix, which git can't read
/// ("unknown error occurred while reading the configuration files").
fn canonical(p: &std::path::Path) -> std::path::PathBuf {
    let c = p.canonicalize().unwrap();
    match c.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) => std::path::PathBuf::from(rest),
        None => c,
    }
}
