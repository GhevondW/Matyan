//! `matyan import` and `matyan link scan` through the binary (cli.md sections 6.23 and 6.24;
//! T-0067, T-0069): this repository's own `tasks/` imported into a temp project, the aliases
//! used as IDs, re-import, the output formats and exit codes, and commit trailers.

mod common;

use std::path::Path;

use common::*;
use serde_json::Value;

fn repo_tasks() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tasks")
}

fn task_files(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("T-") && n.ends_with(".md"))
        .collect();
    v.sort();
    v
}

fn frontmatter(dir: &Path, file: &str, key: &str) -> String {
    let text = std::fs::read_to_string(dir.join(file)).unwrap();
    text.lines()
        .find_map(|l| l.strip_prefix(&format!("{key}: ")))
        .unwrap()
        .to_string()
}

#[test]
fn the_repositorys_tasks_import_and_reimport() {
    let w = World::new();
    let m = w.laptop();
    let tasks = m.dir.join("tasks");
    copy_dir(&repo_tasks(), &tasks, &[]);
    let files = task_files(&tasks);
    let n = files.len();

    // Dry run: the plan, nothing written.
    let before = m.change_count();
    let o = m.ok(&["import", "--dry-run"]);
    assert!(
        o.stdout.starts_with("T-0001 -> new  would create\n"),
        "{}",
        o.stdout
    );
    assert!(
        o.stdout.ends_with(&format!(
            "dry run: {n} files: {n} to create, 0 to update, 0 unchanged; nothing written\n"
        )),
        "{}",
        o.stdout
    );
    assert_eq!(m.change_count(), before);

    let o = m.ok(&["import"]);
    let lines: Vec<&str> = o.stdout.lines().collect();
    assert_eq!(lines.len(), n + 1);
    assert!(lines[0].starts_with("T-0001 -> mt-") && lines[0].ends_with("  created"));
    assert_eq!(
        *lines.last().unwrap(),
        format!("imported {n} files: {n} created, 0 updated, 0 unchanged")
    );
    assert_eq!(m.change_count(), before + n);

    // Every task is a ticket with its alias, title and status (BOARD.md in Matyan).
    let all = m.json(&["list", "--all"]);
    assert_eq!(all["total"], n);
    for f in &files {
        let id = frontmatter(&tasks, f, "id");
        let v = m.json(&["show", &id]);
        let t = &v["ticket"];
        assert_eq!(t["links"][0], format!("alias:{id}"), "{f}");
        assert_eq!(t["status"], frontmatter(&tasks, f, "status"), "{f}");
        assert_eq!(
            t["labels"][0],
            format!("milestone:{}", frontmatter(&tasks, f, "milestone"))
        );
        assert_eq!(t["fields"]["import"]["source"], format!("tasks/{f}"));
    }

    // A task with dependencies and a handoff, shown by alias.
    let o = m.ok(&["show", "T-0033", "--notes", "last"]);
    assert!(
        o.stdout
            .contains("Git runner and data-branch plumbing for branch mode"),
        "{}",
        o.stdout
    );
    assert!(o.stdout.contains("deps      mt-"), "{}", o.stdout);
    assert!(
        o.stdout.contains("  links     alias:T-0033"),
        "{}",
        o.stdout
    );
    assert!(o.stdout.contains("handoff\n"), "{}", o.stdout);
    let v = m.json(&["show", "T-0004"]);
    assert_eq!(v["ticket"]["deps"].as_array().unwrap().len(), 2);
    for d in v["ticket"]["deps"].as_array().unwrap() {
        assert_eq!(v["ticket"]["dep_status"][d.as_str().unwrap()], "done");
    }
    // The agent's compact view, by alias too.
    let o = m.agent_ok("claude-code", "s1", &["show", "T-0063"]);
    assert!(o.stdout.contains("links=alias:T-0063"), "{}", o.stdout);
    assert!(
        o.stdout.contains("--- description\n## Goal\n"),
        "{}",
        o.stdout
    );

    // Re-import: nothing to do.
    let o = m.ok(&["import"]);
    assert_eq!(
        o.stdout,
        format!("imported {n} files: 0 created, 0 updated, {n} unchanged\n")
    );
    assert_eq!(m.change_count(), before + n);

    // A changed file: only it, only what changed.
    let path = tasks.join(files.iter().find(|f| f.starts_with("T-0070")).unwrap());
    let text = std::fs::read_to_string(&path).unwrap();
    // Change the status and the Handoff section whatever they say today: the test reads the
    // repository's live task files, which change as work moves on.
    let status = text
        .lines()
        .find_map(|l| l.strip_prefix("status: "))
        .unwrap()
        .to_string();
    let new_status = if status == "in_progress" {
        "review"
    } else {
        "in_progress"
    };
    let (head, _) = text.split_once("## Handoff\n").unwrap();
    let edited = format!(
        "{}## Handoff\nStarted: asked the human.\n",
        head.replacen(
            &format!("status: {status}"),
            &format!("status: {new_status}"),
            1
        )
    );
    std::fs::write(&path, edited).unwrap();
    let v = m.json(&["import"]);
    let changed: Vec<&Value> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["action"] != "unchanged")
        .collect();
    assert_eq!(changed.len(), 1, "{v}");
    assert_eq!(changed[0]["alias"], "T-0070");
    assert_eq!(changed[0]["action"], "updated");
    assert_eq!(
        changed[0]["changes"],
        serde_json::json!(["status", "handoff", "import"])
    );
    assert_eq!(v["writes"].as_array().unwrap().len(), 1);
    let o = m.ok(&["show", "T-0070", "--notes", "last"]);
    assert!(
        o.stdout.contains("Started: asked the human."),
        "{}",
        o.stdout
    );

    // The aliases work in writes too.
    let o = m.agent_ok("claude-code", "s1", &["claim", "T-0063"]);
    assert!(o.stdout.starts_with("claimed mt-"), "{}", o.stdout);
}

#[test]
fn import_errors_and_flags() {
    let w = World::new();
    let m = w.laptop();
    let tasks = m.dir.join("tasks");
    std::fs::create_dir_all(&tasks).unwrap();
    std::fs::write(
        tasks.join("T-0001-good.md"),
        "---\nid: T-0001\ntitle: Good\nstatus: open\nmilestone: M1\ndepends_on: []\ncreated: \
         2026-12-20\nupdated: 2026-12-20\n---\n## Goal\nG.\n\n## Acceptance criteria\n- [ ] A.\n\n\
         ## Notes\nN.\n\n## Handoff\nNot started.\n",
    )
    .unwrap();
    std::fs::write(
        tasks.join("T-0002-bad.md"),
        "---\nid: T-0002\ntitle: Bad: unquoted\nstatus: todo\nmilestone: M1\ndepends_on: \
         []\ncreated: 2026-12-20\nupdated: 2026-12-20\n---\n## Goal\nG.\n",
    )
    .unwrap();
    let before = m.change_count();
    // Exit 2, every bad file and line listed, nothing written.
    let o = m.run(&["import"]);
    assert_eq!(o.code, 2, "{}", o.stderr);
    assert!(
        o.stderr.starts_with(
            "error: 2 task files can't be imported; nothing was imported:\n  \
             tasks/T-0001-good.md:4: status open is not a status of this project"
        ),
        "{}",
        o.stderr
    );
    assert!(
        o.stderr.contains(
            "\n  tasks/T-0002-bad.md:3: a title that contains \": \" or \" #\" must be in double \
             quotes\n"
        ),
        "{}",
        o.stderr
    );
    assert!(
        o.stderr
            .contains("hint: fix the files, or import the others with --skip-invalid")
    );
    let v = m.run(&["import", "--json"]).json();
    assert_eq!(v["error"]["code"], "E_ARG");
    assert_eq!(m.change_count(), before);
    // --status-map and --skip-invalid.
    let o = m.ok(&["import", "--status-map", "open=todo", "--skip-invalid"]);
    assert!(o.stdout.contains("T-0001 -> mt-"), "{}", o.stdout);
    assert!(
        o.stdout
            .contains("T-0002  skipped (line 3: a title that contains"),
        "{}",
        o.stdout
    );
    assert!(
        o.stdout
            .ends_with("imported 2 files: 1 created, 0 updated, 0 unchanged, 1 skipped\n"),
        "{}",
        o.stdout
    );
    assert_eq!(m.json(&["show", "T-0001"])["ticket"]["status"], "todo");
    // Another directory, by path; -C works with the default `tasks`.
    let other = w.base.join("elsewhere");
    std::fs::create_dir_all(&other).unwrap();
    assert_eq!(m.run(&["import", other.to_str().unwrap()]).code, 2);
    let mut c = m.cmd(&[
        "-C",
        m.dir.to_str().unwrap(),
        "import",
        "--dry-run",
        "--status-map",
        "open=todo",
        "--skip-invalid",
    ]);
    c.current_dir(&w.base);
    let o = output(c);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stdout.contains("1 unchanged, 1 skipped"), "{}", o.stdout);
    assert_eq!(m.run(&["import", "--status-map", "open"]).code, 2);
}

#[test]
fn link_scan_links_trailers_from_the_code_repo() {
    let w = World::new();
    let m = w.machine("laptop", "alice");
    git(&m.dir, &["init", "-q", "-b", "main"]);
    m.ok(&["init", "--prefix", "mt"]);
    let a = m.create("Linked by ID", &[]);
    let tasks = m.dir.join("tasks");
    std::fs::create_dir_all(&tasks).unwrap();
    std::fs::write(
        tasks.join("T-0007-x.md"),
        "---\nid: T-0007\ntitle: Linked by alias\nstatus: todo\nmilestone: M4\ndepends_on: \
         []\ncreated: 2026-12-20\nupdated: 2026-12-20\n---\n## Goal\nG.\n\n## Acceptance \
         criteria\n- [ ] A.\n\n## Notes\n\n## Handoff\n",
    )
    .unwrap();
    m.ok(&["import"]);
    let commit = |file: &str, msg: &str| {
        std::fs::write(m.dir.join(file), msg).unwrap();
        git(&m.dir, &["add", file]);
        git(&m.dir, &["commit", "-q", "-m", msg]);
        git(&m.dir, &["rev-parse", "HEAD"])
    };
    let c1 = commit("a.txt", &format!("Fix A\n\nTicket: {a}, T-0007\n"));
    let c2 = commit("b.txt", "Fix B\n\nTicket: T-0099\n");
    let o = m.ok(&["link", "scan"]);
    assert_eq!(
        o.stdout,
        "scanned 2 commits: 3 Ticket trailers; linked 2 new commits to 2 tickets\n"
    );
    assert_eq!(
        o.stderr,
        format!("warning: unknown ticket T-0099 in commit {}\n", &c2[..7])
    );
    let v = m.json(&["show", "T-0007"]);
    assert!(
        v["ticket"]["links"]
            .as_array()
            .unwrap()
            .contains(&Value::String(format!("commit:{c1}"))),
        "{v}"
    );
    // Again: nothing new.
    let o = m.ok(&["link", "scan"]);
    assert_eq!(
        o.stdout,
        "scanned 0 commits: 0 Ticket trailers; linked 0 new commits to 0 tickets\n"
    );
    // --all --dry-run in JSON; the agent gets the human text in compact mode.
    let v = m.json(&["link", "scan", "--all", "--dry-run"]);
    assert_eq!(v["scanned"], 2);
    assert_eq!(v["already_linked"], 2);
    assert_eq!(v["linked"], serde_json::json!([]));
    assert_eq!(v["unknown"][0]["value"], "T-0099");
    assert_eq!(v["unknown"][0]["commit"], c2.as_str());
    assert_eq!(v["notices"][0]["kind"], "unknown_ticket");
    let c3 = commit("c.txt", &format!("Fix C\n\nTicket: {a}\n"));
    let o = m.agent_ok("claude-code", "s1", &["link", "scan", "--dry-run"]);
    assert_eq!(
        o.stdout,
        format!(
            "would link {a}  {}\ndry run: scanned 1 commit: 1 Ticket trailer; would link 1 new \
             commit to 1 ticket\n",
            &c3[..7]
        )
    );
    let o = m.ok(&["link", "scan", "-q"]);
    assert_eq!(o.stdout.trim(), a);
    // A bad range is an argument error.
    let o = m.run(&["link", "scan", "--rev", "no-such-ref..HEAD"]);
    assert_eq!(o.code, 2, "{}", o.stderr);
    assert!(
        o.stderr
            .starts_with("error: git can't read the range no-such-ref..HEAD: "),
        "{}",
        o.stderr
    );
    assert_eq!(m.run(&["link", "scan", "--rev", "-x"]).code, 2);
}
