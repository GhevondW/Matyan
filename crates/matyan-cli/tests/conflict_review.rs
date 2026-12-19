//! Conflict review from the shell (T-0065, requirement R1): two machines write concurrently,
//! their change files meet as a sync would bring them, and the human resolves every conflict
//! kind with every choice of `matyan resolve`. The other machine then sees the same state.

mod common;

use std::collections::BTreeMap;

use common::*;
use matyan_core::{Actor, ActorKind, Hlc, Op, TicketId};
use serde_json::{Value, json};

/// The conflict on `ticket` (unresolved unless `all`).
fn conflict_on(m: &Machine, ticket: &str, all: bool) -> Value {
    let mut args = vec!["conflicts", ticket];
    if all {
        args.push("--all");
    }
    let v = m.json(&args);
    let list = v["conflicts"].as_array().unwrap();
    assert_eq!(list.len(), 1, "{v}");
    list[0].clone()
}

fn resolve(m: &Machine, cf: &str, flags: &[&str]) -> String {
    let mut args = vec!["resolve", cf];
    args.extend_from_slice(flags);
    m.ok(&args).stdout.trim().to_string()
}

#[test]
fn every_choice_on_field_conflicts() {
    let w = World::new();
    let laptop = w.laptop();
    let names = [
        "keep", "ours", "theirs", "pick", "dismiss", "set", "delete", "update",
    ];
    let tickets: Vec<String> = names.iter().map(|n| laptop.create(n, &[])).collect();
    let desk = w.second(&laptop);
    // laptop sets priority 3, desk (later) priority 1, on every ticket.
    for t in &tickets {
        laptop.ok(&["update", t, "-p", "3"]);
    }
    std::thread::sleep(std::time::Duration::from_millis(5));
    for t in &tickets {
        desk.ok(&["update", t, "-p", "1"]);
    }
    sync(&laptop, &desk);
    let mut cfs = BTreeMap::new();
    for (n, t) in names.iter().zip(&tickets) {
        let c = conflict_on(&laptop, t, false);
        assert_eq!(c["kind"], "field");
        assert_eq!(c["field"], "priority");
        // On laptop, a is ours (3) and b is theirs (1); the later write stands.
        assert_eq!(c["candidates"][0]["ours"], true);
        assert_eq!(c["candidates"][0]["value"], 3);
        assert_eq!(c["candidates"][1]["value"], 1);
        assert_eq!(laptop.json(&["show", t])["ticket"]["priority"], 1);
        // On desk, the same conflict ID, seen from the other side.
        let d = conflict_on(&desk, t, false);
        assert_eq!(d["id"], c["id"]);
        assert_eq!(d["candidates"][1]["ours"], true);
        cfs.insert(*n, c["id"].as_str().unwrap().to_string());
    }
    // The inbox lists them with the fix-it commands.
    let o = laptop.ok(&["inbox", "--conflicts"]);
    assert!(o.stdout.starts_with("CONFLICTS (8)\n"), "{}", o.stdout);
    assert!(
        o.stdout
            .contains("priority  3 (ours, laptop) vs 1 (theirs, desk); now 1"),
        "{}",
        o.stdout
    );
    let o = laptop.ok(&["show", &cfs["keep"]]);
    assert!(o.stdout.contains("resolve"), "{}", o.stdout);

    assert_eq!(
        resolve(&laptop, &cfs["keep"], &["--keep"]),
        format!("resolved {} (keep: priority stays 1)", cfs["keep"])
    );
    assert_eq!(
        resolve(&laptop, &cfs["ours"], &["--ours"]),
        format!("resolved {} (ours: priority 1->3)", cfs["ours"])
    );
    assert_eq!(
        resolve(&laptop, &cfs["theirs"], &["--theirs"]),
        format!("resolved {} (theirs: priority stays 1)", cfs["theirs"])
    );
    assert_eq!(
        resolve(&laptop, &cfs["pick"], &["--pick", "a"]),
        format!("resolved {} (ours: priority 1->3)", cfs["pick"])
    );
    assert_eq!(
        resolve(&laptop, &cfs["dismiss"], &["--dismiss"]),
        format!("resolved {} (dismiss: priority stays 1)", cfs["dismiss"])
    );
    assert_eq!(
        resolve(&laptop, &cfs["set"], &["--set", "0"]),
        format!("resolved {} (edit: edited)", cfs["set"])
    );
    // --delete needs a confirmation (none without a terminal), then deletes and resolves.
    let o = laptop.run(&["resolve", &cfs["delete"], "--delete", "--json"]);
    assert_eq!(o.code, 2, "{}", o.stdout);
    assert_eq!(o.json()["error"]["code"], "E_ARG");
    resolve(&laptop, &cfs["delete"], &["--delete", "--yes"]);
    // The conflict flags of `update`: resolve in the same change as an edit.
    let v = laptop.json(&[
        "update",
        &tickets[7],
        "-p",
        "4",
        "--resolve",
        &cfs["update"],
    ]);
    assert_eq!(v["write"]["resolved"][0]["choice"], "edit");

    // Errors: a bad label, a choice that needs a single candidate, an unknown conflict.
    let o = laptop.run(&["resolve", &cfs["keep"], "--pick", "z", "--json"]);
    assert_eq!(
        o.json()["writes"][0]["resolved"][0]["skipped"],
        true,
        "{}",
        o.stdout
    );
    let o = laptop.run(&["resolve", "cf-000000000000", "--keep"]);
    assert_eq!(o.code, 3, "{}", o.stderr);
    let o = laptop.run(&["resolve", &cfs["keep"], "--keep", "--ours"]);
    assert_eq!(o.code, 2);

    let expect: Vec<(&str, i64)> = vec![
        ("keep", 1),
        ("ours", 3),
        ("theirs", 1),
        ("pick", 3),
        ("dismiss", 1),
        ("set", 0),
        ("update", 4),
    ];
    // After a sync, desk sees every conflict resolved and the chosen values.
    sync(&laptop, &desk);
    for m in [&laptop, &desk] {
        assert!(
            m.json(&["inbox", "--conflicts"])["conflicts"]
                .as_array()
                .unwrap()
                .is_empty(),
            "{}",
            m.machine
        );
        for (n, p) in &expect {
            let i = names.iter().position(|x| x == n).unwrap();
            let t = m.json(&["show", &tickets[i]]);
            assert_eq!(t["ticket"]["priority"], *p, "{} {n}", m.machine);
            let c = &t["ticket"]["conflicts"][0];
            assert_eq!(c["resolved"], true, "{} {n}: {t}", m.machine);
        }
        let del = m.json(&["show", &tickets[6]]);
        assert_eq!(del["ticket"]["deleted"], true);
    }
    // desk recorded who resolved and how.
    let c = conflict_on(&desk, &tickets[1], true);
    assert_eq!(c["resolved_by"]["actor"], "laptop/alice");
    assert_eq!(c["resolved_by"]["choice"], "ours");
}

#[test]
fn ours_and_theirs_need_exactly_one_candidate_and_all_skips_what_does_not_apply() {
    let w = World::new();
    let laptop = w.laptop();
    let a = laptop.create("Three ways", &[]);
    let b = laptop.create("Two ways", &[]);
    let desk = w.second(&laptop);
    // A third writer on another replica: two "theirs" candidates for a.
    let other = Actor {
        kind: ActorKind::Human,
        name: "carol".into(),
        machine: "tablet".into(),
        model: None,
        session: None,
        extra: BTreeMap::new(),
    };
    laptop.ok(&["update", &a, "-t", "bug"]);
    laptop.ok(&["update", &b, "-t", "bug"]);
    std::thread::sleep(std::time::Duration::from_millis(5));
    desk.ok(&["update", &a, "-t", "feature"]);
    desk.ok(&["update", &b, "-t", "feature"]);
    sync(&laptop, &desk);
    laptop.drop_change(
        "tab1etrep1",
        other,
        Hlc::new(now_ms() + 50, 0),
        vec![Op::Set {
            ticket: TicketId::parse(&a).unwrap(),
            field: "type".into(),
            value: json!("chore"),
        }],
    );
    // On a: laptop's "bug" vs desk's "feature", then desk's vs carol's "chore" (both theirs).
    let v = laptop.json(&["conflicts", &a]);
    let list = v["conflicts"].as_array().unwrap();
    assert_eq!(list.len(), 2, "{v}");
    let ours_count = |c: &Value| {
        c["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["ours"] == true)
            .count()
    };
    let both_theirs = list.iter().find(|c| ours_count(c) == 0).unwrap();
    let id = both_theirs["id"].as_str().unwrap();
    for flag in ["--theirs", "--ours"] {
        let o = laptop.run(&["resolve", id, flag, "--json"]);
        assert_eq!(o.code, 4, "{}", o.stdout);
        let e = o.json();
        assert_eq!(e["error"]["code"], "E_CHOICE");
        assert!(
            e["error"]["message"]
                .as_str()
                .unwrap()
                .contains("choose with pick"),
            "{e}"
        );
    }
    // --all --ours: every conflict with exactly one ours candidate, one change per ticket;
    // the other is skipped and listed.
    let v = laptop.json(&["resolve", "--all", "--ours", "--yes"]);
    assert_eq!(v["writes"].as_array().unwrap().len(), 2, "{v}");
    assert_eq!(v["skipped"][0]["conflict"], id);
    assert_eq!(v["skipped"][0]["reason"], "0 candidates are ours");
    assert_eq!(laptop.json(&["show", &a])["ticket"]["type"], "bug");
    assert_eq!(laptop.json(&["show", &b])["ticket"]["type"], "bug");
    // Setting the field after seeing every candidate resolved the skipped one implicitly.
    assert!(
        laptop.json(&["conflicts"])["conflicts"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{}",
        laptop.ok(&["conflicts"]).stdout
    );
    let c = laptop.json(&["show", id])["conflict"].clone();
    assert_eq!(c["resolved"], true);
    assert_eq!(c["resolved_by"]["choice"], Value::Null, "{c}");
}

#[test]
fn description_conflicts_resolve_by_version_or_by_hand() {
    let w = World::new();
    let laptop = w.laptop();
    let base = "Intro.\n- [ ] the step\nOutro.\n";
    let tickets: Vec<String> = ["ours", "theirs", "edit", "keep"]
        .iter()
        .map(|n| laptop.create(n, &["-d", base]))
        .collect();
    let desk = w.second(&laptop);
    for t in &tickets {
        laptop.ok(&["update", t, "--replace", "- [ ] the step", "- [x] the step"]);
    }
    std::thread::sleep(std::time::Duration::from_millis(5));
    for t in &tickets {
        desk.ok(&[
            "update",
            t,
            "--replace",
            "- [ ] the step",
            "- [ ] the step, twice",
        ]);
    }
    sync(&laptop, &desk);
    let laptop_text = "Intro.\n- [x] the step\nOutro.\n";
    let desk_text = "Intro.\n- [ ] the step, twice\nOutro.\n";
    let cf = |t: &str| {
        let c = conflict_on(&laptop, t, false);
        assert_eq!(c["kind"], "desc");
        c["id"].as_str().unwrap().to_string()
    };
    // The later edit wins the hunk; the losing text is a revision note.
    let t = laptop.json(&["show", &tickets[0]]);
    assert_eq!(t["ticket"]["description"], desk_text);
    assert!(
        t["ticket"]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["kind"] == "revision" && n["body"] == laptop_text),
        "{t}"
    );
    let c0 = cf(&tickets[0]);
    assert_eq!(
        resolve(&laptop, &c0, &["--ours"]),
        format!("resolved {c0} (ours: description set to a's version)")
    );
    assert_eq!(
        laptop.json(&["show", &tickets[0]])["ticket"]["description"],
        laptop_text
    );
    let c1 = cf(&tickets[1]);
    assert_eq!(
        resolve(&laptop, &c1, &["--theirs"]),
        format!("resolved {c1} (theirs: description stays as b's)")
    );
    let c3 = cf(&tickets[3]);
    assert_eq!(
        resolve(&laptop, &c3, &["--keep"]),
        format!("resolved {c3} (keep: description stays merged)")
    );
    // --edit opens the editor on the text with the overlapping hunk between markers; the CLI
    // refuses to save while markers remain; saving a clean text resolves the conflict.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let c2 = cf(&tickets[2]);
        let seen = w.base.join("seen.txt");
        let lazy = w.base.join("lazy.sh");
        std::fs::write(
            &lazy,
            format!(
                "#!/bin/sh\ncp \"$1\" '{}'\nprintf 'Changed but\\n=======\\nleft\\n' >> \"$1\"\n",
                seen.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&lazy, std::fs::Permissions::from_mode(0o755)).unwrap();
        let before = laptop.change_count();
        let mut c = laptop.cmd(&["resolve", &c2, "--edit"]);
        c.env("EDITOR", &lazy);
        let o = output(c);
        assert_eq!(o.code, 2, "{}{}", o.stdout, o.stderr);
        assert!(
            o.stderr.contains("still has conflict markers"),
            "{}",
            o.stderr
        );
        assert_eq!(laptop.change_count(), before);
        assert_eq!(
            std::fs::read_to_string(&seen).unwrap(),
            "Intro.\n<<<<<<< a laptop/alice (ours)\n- [x] the step\n||||||| base\n- [ ] the step\n\
             =======\n- [ ] the step, twice\n>>>>>>> b desk/bob (theirs)\nOutro.\n"
        );
        let script = w.base.join("editor.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf 'Intro.\\n- [x] the step, twice\\nOutro.\\n' > \"$1\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut c = laptop.cmd(&["resolve", &c2, "--edit"]);
        c.env("EDITOR", &script);
        let o = output(c);
        assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
        assert_eq!(o.stdout.trim(), format!("resolved {c2} (edit: edited)"));
        assert_eq!(
            laptop.json(&["show", &tickets[2]])["ticket"]["description"],
            "Intro.\n- [x] the step, twice\nOutro.\n"
        );
    }
    sync(&laptop, &desk);
    assert_eq!(
        desk.json(&["show", &tickets[0]])["ticket"]["description"],
        laptop_text
    );
    let open = desk.json(&["inbox", "--conflicts"]);
    let left = open["conflicts"].as_array().unwrap().len();
    assert_eq!(left, if cfg!(unix) { 0 } else { 1 }, "{open}");
}

#[test]
fn delete_claim_and_create_conflicts() {
    let w = World::new();
    let laptop = w.laptop();
    let d1 = laptop.create("Deleted here, edited there", &[]);
    let d2 = laptop.create("Deleted here, edited there, restored", &[]);
    let c1 = laptop.create("Claimed on both", &[]);
    let desk = w.second(&laptop);
    laptop.ok(&["update", &d1, "--delete"]);
    laptop.ok(&["update", &d2, "--delete"]);
    laptop.agent_ok("claude-code", "s1", &["claim", &c1]);
    std::thread::sleep(std::time::Duration::from_millis(5));
    desk.ok(&["update", &d1, "--title", "Edited on desk"]);
    desk.ok(&["update", &d2, "--title", "Edited on desk too"]);
    desk.agent_ok("codex", "d1", &["claim", &c1]);
    sync(&laptop, &desk);

    // delete: X is the delete (ours here) or the edit (theirs).
    let x = conflict_on(&laptop, &d1, false);
    assert_eq!(x["kind"], "delete");
    let id = x["id"].as_str().unwrap();
    assert_eq!(
        resolve(&laptop, id, &["--ours"]),
        format!("resolved {id} (ours: stays deleted)")
    );
    let x = conflict_on(&laptop, &d2, false);
    let id = x["id"].as_str().unwrap();
    assert_eq!(
        resolve(&laptop, id, &["--theirs"]),
        format!("resolved {id} (theirs: restored)")
    );
    assert_eq!(laptop.json(&["show", &d2])["ticket"]["deleted"], false);
    assert_eq!(
        laptop.json(&["show", &d2])["ticket"]["title"],
        "Edited on desk too"
    );

    // claim: only keep or dismiss; not in the inbox, but listed by `conflicts`.
    let x = conflict_on(&laptop, &c1, false);
    assert_eq!(x["kind"], "claim");
    let id = x["id"].as_str().unwrap().to_string();
    for flag in ["--ours", "--theirs", "--pick", "--set"] {
        let mut args = vec!["resolve", id.as_str(), flag];
        if flag == "--pick" {
            args.push("a");
        }
        if flag == "--set" {
            args.push("1");
        }
        args.push("--json");
        let o = laptop.run(&args);
        assert_eq!(o.code, 4, "{flag}: {}", o.stdout);
        assert_eq!(o.json()["error"]["code"], "E_CHOICE", "{flag}");
    }
    assert_eq!(
        resolve(&laptop, &id, &["--keep"]),
        format!("resolved {id} (keep: claim stays)")
    );

    // create: an ID collision (two machines created the same ID); split is not in v1.
    let col = TicketId::parse("mt-c0111").unwrap();
    for (rep, name, title, t) in [
        ("c011rep1a", "erin", "From A", now_ms() + 10),
        ("c011rep1b", "frank", "From B", now_ms() + 20),
    ] {
        let actor = Actor {
            kind: ActorKind::Human,
            name: name.into(),
            machine: rep.into(),
            model: None,
            session: None,
            extra: BTreeMap::new(),
        };
        laptop.drop_change(
            rep,
            actor,
            Hlc::new(t, 0),
            vec![
                Op::Create {
                    ticket: col.clone(),
                },
                Op::Set {
                    ticket: col.clone(),
                    field: "title".into(),
                    value: json!(title),
                },
            ],
        );
    }
    let creates: Vec<Value> = laptop.json(&["conflicts", col.as_str()])["conflicts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["kind"] == "create")
        .cloned()
        .collect();
    assert_eq!(creates.len(), 1, "{creates:?}");
    let id = creates[0]["id"].as_str().unwrap().to_string();
    let o = laptop.run(&["resolve", &id, "--theirs", "--json"]);
    assert_eq!(o.json()["error"]["code"], "E_CHOICE", "{}", o.stdout);
    assert!(
        o.json()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("split_from:"),
        "{}",
        o.stdout
    );
    resolve(&laptop, &id, &["--keep"]);

    // An already resolved conflict is skipped and reported, not an error: desk resolves the
    // claim conflict too, before it hears of laptop's resolution.
    let on_desk = conflict_on(&desk, &c1, false);
    let o = desk.ok(&["resolve", on_desk["id"].as_str().unwrap(), "--dismiss"]);
    assert!(o.stdout.starts_with("resolved "), "{}", o.stdout);
    sync(&laptop, &desk);
    let o = laptop.ok(&["resolve", x["id"].as_str().unwrap(), "--keep"]);
    assert!(
        o.stdout
            .trim()
            .ends_with("already resolved by laptop/alice"),
        "{}",
        o.stdout
    );
    assert!(o.stdout.starts_with("skipped "), "{}", o.stdout);
}
