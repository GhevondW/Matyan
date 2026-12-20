//! Regressions from the code review of the CLI (mt-fd33c): each test failed before its fix.

mod common;

use std::process::Stdio;

use common::*;

const AGENT: &str = "claude-code";

fn notice_lines(stdout: &str) -> Vec<&str> {
    stdout.lines().take_while(|l| l.starts_with("! ")).collect()
}

/// A priority conflict on a new ticket: laptop wrote 3, desk (later) 1. Returns the ticket and
/// the conflict ID.
fn field_conflict(laptop: &Machine, w: &World) -> (String, String) {
    let id = laptop.create("Contested", &[]);
    let desk = w.second(laptop);
    laptop.ok(&["update", &id, "-p", "3"]);
    std::thread::sleep(std::time::Duration::from_millis(5));
    desk.ok(&["update", &id, "-p", "1"]);
    sync(laptop, &desk);
    let cf = conflict_of(laptop, "field")["id"]
        .as_str()
        .unwrap()
        .to_string();
    (id, cf)
}

/// Runs `cmd` with `input` on its stdin.
fn with_stdin(mut cmd: std::process::Command, input: &str) -> Out {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
    }
    let o = child.wait_with_output().unwrap();
    Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

#[test]
fn desc_file_replaces_from_the_sessions_base_like_desc() {
    let w = World::new();
    let m = w.laptop();
    let id = m.create("Described", &[]);
    m.agent_ok(AGENT, "s1", &["update", &id, "--desc", "one\ntwo\nthree\n"]);
    // The human adds a line after the agent's write.
    m.ok(&["update", &id, "--append", "four"]);
    // The agent rewrites its own text from a file: the base is its write (mcp.md 3.6), so the
    // human's line is merged in, not lost.
    std::fs::write(m.dir.join("desc.md"), "ONE\ntwo\nthree\n").unwrap();
    m.agent_ok(AGENT, "s1", &["update", &id, "--desc-file", "desc.md"]);
    let v = m.json(&["show", &id]);
    assert_eq!(v["ticket"]["description"], "ONE\ntwo\nthree\n\nfour", "{v}");
}

#[test]
fn path_arguments_are_relative_to_dash_c() {
    let w = World::new();
    let m = w.laptop();
    std::fs::write(m.dir.join("desc.md"), "From a file.\n").unwrap();
    std::fs::write(m.dir.join("ctx.md"), "Context from a file.\n").unwrap();
    let dir = m.dir.to_str().unwrap().to_string();
    // Started outside the project, with -C naming it (cli.md section 2: as if started there).
    let run = |args: &[&str]| {
        let mut a = vec!["-C", dir.as_str()];
        a.extend_from_slice(args);
        let mut c = m.cmd(&a);
        c.current_dir(&w.base);
        output(c)
    };
    let o = run(&["create", "Filed", "--desc-file", "desc.md", "-q"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let id = o.stdout.trim().to_string();
    assert_eq!(
        m.json(&["show", &id])["ticket"]["description"],
        "From a file.\n"
    );
    let o = run(&["config", "set", "context", "--file", "ctx.md"]);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    let v = m.json(&["config", "get", "context"]);
    assert_eq!(
        v["value"].as_str().unwrap().trim_end(),
        "Context from a file.",
        "{v}"
    );
}

#[test]
fn a_ticket_the_session_only_commented_on_gets_its_conflict_notices() {
    let w = World::new();
    let laptop = w.laptop();
    let id = laptop.create("Commented", &[]);
    let desk = w.second(&laptop);
    // The session's only write to the ticket is a comment: the MCP server counts it as
    // touched, and so must the CLI's session file (cli.md section 7).
    laptop.agent_ok(AGENT, "s1", &["comment", &id, "Looking into it."]);
    laptop.ok(&["update", &id, "-p", "3"]);
    desk.ok(&["update", &id, "-p", "1"]);
    sync(&laptop, &desk);
    let cf = conflict_of(&laptop, "field")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let o = laptop.agent_ok(AGENT, "s1", &["next"]);
    assert!(
        notice_lines(&o.stdout)
            .iter()
            .any(|l| l.starts_with(&format!("! conflict {cf} "))),
        "{}",
        o.stdout
    );
}

#[test]
fn quiet_prints_only_ids_for_an_agent_too() {
    let w = World::new();
    let m = w.laptop();
    let o = m.agent_ok(AGENT, "s1", &["create", "Quiet", "-q"]);
    let id = o.stdout.trim().to_string();
    assert!(
        id.starts_with("mt-") && !id.contains(char::is_whitespace),
        "{}",
        o.stdout
    );
    assert_eq!(m.json(&["show", &id])["ticket"]["title"], "Quiet");
    // The notices still reach the agent, on stderr, and stdout stays only IDs.
    m.ok(&["trust", "--revoke"]);
    let o = m.agent_ok(AGENT, "s1", &["list", "-q"]);
    assert_eq!(o.stdout.trim(), id, "{}", o.stdout);
    assert!(o.stderr.contains("! untrusted: "), "{}", o.stderr);
}

#[test]
fn argument_errors_are_json_with_format_json_in_two_words() {
    let w = World::new();
    let m = w.laptop();
    let o = m.run(&["--format", "json", "list", "--bogus"]);
    assert_eq!(o.code, 2);
    assert_eq!(o.json()["error"]["code"], "E_ARG", "{}", o.stdout);
}

#[test]
fn resolve_edit_of_a_field_prompts_only_on_a_terminal_in_the_human_format() {
    let w = World::new();
    let laptop = w.laptop();
    let (id, cf) = field_conflict(&laptop, &w);
    let before = laptop.change_count();
    // stdin at its end (human format) and --json: refused, nothing read as an empty value.
    for extra in [&[][..], &["--json"][..]] {
        let mut a = vec!["resolve", cf.as_str(), "--edit"];
        a.extend_from_slice(extra);
        let o = laptop.run(&a);
        assert_eq!(o.code, 2, "{}{}", o.stdout, o.stderr);
        assert!(
            format!("{}{}", o.stdout, o.stderr).contains("--edit needs a terminal"),
            "{}{}",
            o.stdout,
            o.stderr
        );
    }
    assert_eq!(laptop.change_count(), before);
    assert_eq!(laptop.json(&["show", &id])["ticket"]["priority"], 1);
}

/// `resolve --edit` of a description conflict: an edit that lands while the editor is open is
/// merged, not overwritten (the base is the head the editor opened on).
#[cfg(unix)]
#[test]
fn resolve_edit_keeps_an_edit_made_while_the_editor_was_open() {
    use std::os::unix::fs::PermissionsExt;
    let w = World::new();
    let laptop = w.laptop();
    let id = laptop.create("Steps", &["-d", "Intro.\n- [ ] the step\nOutro.\n"]);
    let desk = w.second(&laptop);
    laptop.ok(&[
        "update",
        &id,
        "--replace",
        "- [ ] the step",
        "- [x] the step",
    ]);
    std::thread::sleep(std::time::Duration::from_millis(5));
    desk.ok(&[
        "update",
        &id,
        "--replace",
        "- [ ] the step",
        "- [ ] the step, twice",
    ]);
    sync(&laptop, &desk);
    let cf = conflict_of(&laptop, "desc")["id"]
        .as_str()
        .unwrap()
        .to_string();
    // The "editor" lets someone else append a line, then saves its resolution.
    let script = w.base.join("editor.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\n\"$MATYAN_BIN\" update \"$TICKET\" --append 'Added meanwhile.' >/dev/null \
         || exit 1\nprintf 'Intro.\\n- [x] the step, twice\\nOutro.\\n' > \"$1\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut c = laptop.cmd(&["resolve", &cf, "--edit"]);
    c.env("EDITOR", &script)
        .env("MATYAN_BIN", BIN)
        .env("TICKET", &id);
    let o = output(c);
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    assert_eq!(
        laptop.json(&["show", &id])["ticket"]["description"],
        "Intro.\n- [x] the step, twice\nOutro.\n\nAdded meanwhile."
    );
}

/// `prime --hook` writes the agent's name into `CLAUDE_ENV_FILE`, which Claude Code sources
/// before every shell command: the value must not run as code or split into words.
#[test]
fn prime_hook_quotes_the_agent_name_in_the_env_file() {
    let w = World::new();
    let m = w.laptop();
    let env_file = m.dir.join("claude.env");
    let name = "a#b c; touch pwned $(touch pwned2) 'q'";
    let mut c = m.cmd(&["prime", "--hook"]);
    c.env("MATYAN_AGENT", name)
        .env("CLAUDE_ENV_FILE", &env_file);
    let o = with_stdin(
        c,
        r#"{"session_id":"8f2c5a1e-0000","hook_event_name":"SessionStart"}"#,
    );
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    // The name as the actor carries it (`#` cleaned to `-`), in single quotes.
    let cleaned = "a-b c; touch pwned $(touch pwned2) 'q'";
    let first = o.stdout.lines().next().unwrap();
    let session = first
        .strip_prefix(&format!(
            "matyan: project demo (mt), trusted; you are laptop/{cleaned}#"
        ))
        .unwrap_or_else(|| panic!("{}", o.stdout));
    let text = std::fs::read_to_string(&env_file).unwrap();
    assert_eq!(
        text,
        format!(
            "export MATYAN_AGENT='a-b c; touch pwned $(touch pwned2) '\\''q'\\'''\n\
             export MATYAN_SESSION={session}\n"
        )
    );
    #[cfg(unix)]
    {
        // Sourced as Claude Code does: nothing runs, and the agent gets its identity back.
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(". \"$1\" && printf '%s|%s' \"$MATYAN_AGENT\" \"$MATYAN_SESSION\"")
            .arg("sh")
            .arg(&env_file)
            .current_dir(&w.base)
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            format!("{cleaned}|{session}")
        );
        assert!(!w.base.join("pwned").exists() && !w.base.join("pwned2").exists());
    }
}

/// Hints name the CLI command, not the MCP call (mt-jfzqf; cli.md 5.1's example).
#[test]
fn hints_name_cli_commands_not_mcp_calls() {
    let w = World::new();
    let laptop = w.laptop();
    let (id, cf) = field_conflict(&laptop, &w);
    laptop.agent_ok(AGENT, "s1", &["claim", &id]);
    // Another session of the same agent, compact and JSON.
    let takeover = format!("if that session has ended, matyan claim {id} --takeover");
    let o = laptop.agent(AGENT, "s2", &["claim", &id]);
    assert_eq!(o.code, 4, "{}", o.stdout);
    assert!(
        o.stdout.ends_with(&format!("\nhint: {takeover}\n")),
        "{}",
        o.stdout
    );
    let v = laptop.agent_json(AGENT, "s2", &["claim", &id]);
    assert_eq!(v["error"]["hint"], takeover.as_str(), "{v}");
    // A deleted ticket, in the human format.
    let gone = laptop.create("Gone", &[]);
    laptop.ok(&["update", &gone, "--delete"]);
    let o = laptop.run(&["claim", &gone]);
    assert_eq!(o.code, 4, "{}", o.stderr);
    assert!(
        o.stderr
            .contains(&format!("hint: matyan update {gone} --restore restores it")),
        "{}",
        o.stderr
    );
    // `show` names the ticket in its restore command.
    let o = laptop.ok(&["show", &gone]);
    assert!(
        o.stdout.contains(&format!(
            "  deleted   yes (matyan update {gone} --restore undoes it)\n"
        )),
        "{}",
        o.stdout
    );
    // The conflict detail ends with the command that keeps the current state.
    let o = laptop.agent_ok(AGENT, "s1", &["show", &cf]);
    assert!(
        o.stdout.trim_end().ends_with(&format!(
            "\nhint: matyan update {id} --resolve {cf} --choice keep"
        )),
        "{}",
        o.stdout
    );
}

/// An agent that runs `matyan trust` is pointed to the human (D17), not to `--yes`.
#[test]
fn an_agent_is_not_told_to_trust_the_project_itself() {
    let w = World::new();
    let m = w.laptop();
    m.ok(&["trust", "--revoke"]);
    let o = m.agent(AGENT, "s1", &["trust"]);
    assert_eq!(o.code, 4, "{}", o.stdout);
    assert!(
        o.stdout.contains(
            "error E_HUMAN_ONLY: trusting a project is the human's decision; ask the human"
        ),
        "{}",
        o.stdout
    );
    assert!(!o.stdout.contains("--yes"), "{}", o.stdout);
    // The human without a terminal still gets the flag that confirms.
    let o = m.run(&["trust"]);
    assert_eq!(o.code, 2);
    assert!(
        o.stderr.contains("run `matyan trust --yes`"),
        "{}",
        o.stderr
    );
}

/// D17: an agent can't grant trust, not even with `--yes`; it may still list and revoke.
#[test]
fn an_agent_cannot_trust_a_project_even_with_yes() {
    let w = World::new();
    let m = w.laptop();
    m.ok(&["trust", "--revoke"]);
    let o = m.agent(AGENT, "s1", &["trust", "--yes"]);
    assert_eq!(o.code, 4, "{}", o.stdout);
    assert!(o.stdout.contains("E_HUMAN_ONLY"), "{}", o.stdout);
    let listed = m.json(&["trust", "--list"]);
    assert_eq!(
        listed["entries"].as_array().map(Vec::len),
        Some(0),
        "{listed}"
    );
    assert_eq!(m.agent(AGENT, "s1", &["trust", "--list"]).code, 0);
    // The human trusts; then the agent may revoke (it only takes trust away).
    m.ok(&["trust", "--yes"]);
    let o = m.agent(AGENT, "s1", &["trust"]);
    assert_eq!(o.code, 0, "already trusted is not an error: {}", o.stdout);
    assert_eq!(m.agent(AGENT, "s1", &["trust", "--revoke"]).code, 0);
}

/// A `view_rejected` warning has the form of mcp.md 4.5: the kind once, then the ticket.
#[test]
fn a_view_rejected_notice_names_its_kind_once() {
    let w = World::new();
    let m = w.laptop();
    m.ok(&["config", "set", "human_only", "[\"done\"]"]);
    let x = m.create("Viewed", &[]);
    let views = m.json(&["views"])["path"].as_str().unwrap().to_string();
    let view = std::path::Path::new(&views).join(format!("{x}.md"));
    let text = std::fs::read_to_string(&view).unwrap();
    std::fs::write(&view, text.replace("status: todo", "status: done")).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&view)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(5))
        .unwrap();
    let o = m.agent_ok(AGENT, "s1", &["show", &x]);
    let want = format!("! view_rejected {x}: status done not applied (");
    assert!(
        notice_lines(&o.stdout).iter().any(|l| l.starts_with(&want)),
        "{}",
        o.stdout
    );
    assert!(
        !o.stdout.contains("view_rejected: view_rejected"),
        "{}",
        o.stdout
    );
}

/// When a refresh finds an invalid file, nothing folded from the partial data is served, event
/// notices included (mcp.md 3.1); they come once the project is valid again.
#[cfg(unix)]
#[test]
fn no_event_notices_from_a_blocked_project() {
    use std::os::unix::fs::PermissionsExt;
    let w = World::new();
    let m = w.laptop();
    let t = m.create("Edited", &[]);
    let v = m.agent_json(AGENT, "s1", &["ask", "Which one?", "--ticket", &t]);
    let q = v["ask"]["short"].as_str().unwrap().to_string();
    m.agent_ok(AGENT, "s1", &["next"]);
    // While the agent's editor is open, the human answers and an invalid file lands.
    let script = w.base.join("editor.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\nenv -u MATYAN_AGENT -u MATYAN_SESSION \"$MATYAN_BIN\" answer \"$Q\" 'this one' \
         >/dev/null || exit 1\nd=$(ls -d \"$DATA\"/ops/*/ | head -1)\nprintf '{\"hand\":\"made\"}' \
         > \"${d}20261220T000000000Z-0-00000000000000000000000000000000.json\"\nsed -i.bak \
         's/^priority: 2$/priority: 3/' \"$1\" && rm -f \"$1.bak\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut c = m.agent_cmd(AGENT, "s1", &["update", &t, "-e"]);
    c.env("EDITOR", &script)
        .env("MATYAN_BIN", BIN)
        .env("Q", &q)
        .env("DATA", m.data_dir());
    let o = output(c);
    assert_eq!(o.code, 6, "{}{}", o.stdout, o.stderr);
    assert!(o.stdout.contains("error E_INVALID_DATA"), "{}", o.stdout);
    assert!(!o.stdout.contains("! answered"), "{}", o.stdout);
    // The bad file goes; the next command tells the answer.
    m.run(&["doctor", "--quarantine"]);
    m.ok(&["list"]);
    let o = m.agent_ok(AGENT, "s1", &["next"]);
    assert!(
        notice_lines(&o.stdout)
            .iter()
            .any(|l| l.starts_with(&format!("! answered {q} "))),
        "{}",
        o.stdout
    );
}
