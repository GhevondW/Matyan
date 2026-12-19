//! `matyan sync`, `matyan status` and `matyan init --data repo:...` through the binary, with
//! two machines (separate Matyan homes and clones) and local bare remotes.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_matyan");

struct World {
    _tmp: tempfile::TempDir,
    root: PathBuf,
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

impl World {
    fn new() -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = canonical(tmp.path());
        std::fs::create_dir_all(root.join("userhome")).unwrap();
        std::fs::write(root.join("gitconfig"), "[init]\n\tdefaultBranch = main\n").unwrap();
        World { _tmp: tmp, root }
    }

    fn env(&self, c: &mut Command) {
        c.env("HOME", self.root.join("userhome"))
            .env("XDG_CONFIG_HOME", self.root.join("userhome"))
            .env("GIT_CONFIG_GLOBAL", self.root.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .stdin(Stdio::null());
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let mut c = Command::new("git");
        c.args(args).current_dir(dir);
        self.env(&mut c);
        let o = c.output().unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    /// `matyan` as the human of machine `m`, in `dir`.
    fn matyan(&self, m: &str, dir: &Path, args: &[&str]) -> Out {
        let mut c = Command::new(BIN);
        c.args(args)
            .current_dir(dir)
            .env("MATYAN_HOME", self.root.join(format!("home-{m}")))
            .env("MATYAN_MACHINE", m)
            .env("MATYAN_HUMAN", format!("{m}-human"))
            .env_remove("CLAUDECODE")
            .env_remove("MATYAN_AGENT")
            .env_remove("MATYAN_SESSION")
            .env_remove("MATYAN_MANIFEST");
        self.env(&mut c);
        let o = c.output().unwrap();
        Out {
            code: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    fn ok(&self, m: &str, dir: &Path, args: &[&str]) -> Out {
        let o = self.matyan(m, dir, args);
        assert_eq!(o.code, 0, "matyan {args:?}:\n{}\n{}", o.stdout, o.stderr);
        o
    }

    fn json(&self, m: &str, dir: &Path, args: &[&str]) -> Value {
        let mut a = args.to_vec();
        a.push("--json");
        let o = self.matyan(m, dir, &a);
        o.json()
    }
}

/// Machine `a` inits branch mode in a code repo pushed to `code.git`; `b` clones it.
fn two_machines(w: &World) -> (PathBuf, PathBuf) {
    let remote = w.root.join("code.git");
    w.git(&w.root, &["init", "-q", "--bare", remote.to_str().unwrap()]);
    let a = w.root.join("a");
    w.git(&w.root, &["init", "-q", a.to_str().unwrap()]);
    std::fs::write(a.join("README.md"), "x\n").unwrap();
    w.git(&a, &["add", "README.md"]);
    w.git(&a, &["commit", "-q", "-m", "init"]);
    w.git(&a, &["remote", "add", "origin", remote.to_str().unwrap()]);
    w.ok("a", &a, &["init", "--prefix", "mt", "--project", "demo"]);
    w.git(&a, &["add", ".matyan.toml"]);
    w.git(&a, &["commit", "-q", "-m", "Connect"]);
    w.git(&a, &["push", "-q", "origin", "main"]);
    let b = w.root.join("b");
    w.git(
        &w.root,
        &["clone", "-q", remote.to_str().unwrap(), b.to_str().unwrap()],
    );
    w.ok("b", &b, &["trust", "--yes"]);
    (a, b)
}

#[test]
fn sync_and_status_between_two_machines() {
    let w = World::new();
    let (a, b) = two_machines(&w);
    w.ok("a", &a, &["create", "From A", "-p", "1"]);

    let st = w.json("a", &a, &["status"]);
    assert_eq!(st["ok"], true, "{st}");
    assert_eq!(st["status"]["pending"], 1);
    assert_eq!(st["status"]["remote"], "origin");
    assert_eq!(st["status"]["ahead"], Value::Null);
    assert_eq!(st["status"]["counts"]["todo"], 1);

    let o = w.ok("a", &a, &["sync"]);
    assert!(o.stdout.contains("committed 1 change ("), "{}", o.stdout);
    assert!(o.stdout.contains("pushed"), "{}", o.stdout);

    let v = w.json("b", &b, &["sync"]);
    assert_eq!(v["ok"], true, "{v}");
    let s = &v["sync"];
    assert_eq!(s["status"], "ok");
    assert_eq!(s["received"], 1);
    assert_eq!(s["received_tickets"].as_array().unwrap().len(), 1);
    assert_eq!(s["remote"], "origin");
    assert_eq!(s["branch"], "matyan-data");
    assert!(s["last_fetch"].is_string());
    for key in [
        "committed",
        "pushed",
        "new_conflicts",
        "claims_lost",
        "rejected",
        "warnings",
        "attempts",
        "git_stderr",
    ] {
        assert!(s.get(key).is_some(), "missing {key}: {s}");
    }
    let list = w.json("b", &b, &["list"]);
    assert_eq!(list["tickets"][0]["title"], "From A");

    let st = w.json("b", &b, &["status"]);
    assert_eq!(st["status"]["pending"], 0);
    assert_eq!(st["status"]["ahead"], 0);
    assert_eq!(st["status"]["behind"], 0);
    let human = w.ok("b", &b, &["status"]).stdout;
    assert!(
        human.contains("sync      0 pending changes; ahead 0, behind 0"),
        "{human}"
    );
    assert!(human.contains("tickets   1 todo,"), "{human}");

    // The compact form, as agents see it.
    let o = w.ok("a", &a, &["sync", "--compact"]);
    assert!(o.stdout.starts_with("synced: "), "{}", o.stdout);

    // --no-push.
    w.ok("b", &b, &["create", "From B"]);
    let v = w.json("b", &b, &["sync", "--no-push"]);
    assert_eq!(v["sync"]["committed"], 1);
    assert_eq!(v["sync"]["push"], Value::Null);
    assert_eq!(w.json("b", &b, &["status"])["status"]["ahead"], 1);
}

#[test]
fn sync_failures_have_their_exit_codes() {
    let w = World::new();
    let (a, b) = two_machines(&w);
    w.ok("a", &a, &["create", "One"]);
    w.ok("a", &a, &["sync"]);
    w.ok("b", &b, &["sync"]);

    // A tampered remote: exit 8, the bad file listed, nothing merged.
    let t = w.root.join("tamper");
    w.git(
        &w.root,
        &[
            "clone",
            "-q",
            "-b",
            "matyan-data",
            w.root.join("code.git").to_str().unwrap(),
            t.to_str().unwrap(),
        ],
    );
    std::fs::write(t.join("ops").join("junk"), "junk\n").unwrap();
    w.git(&t, &["add", "-A"]);
    w.git(&t, &["commit", "-q", "-m", "junk"]);
    w.git(&t, &["push", "-q", "origin", "matyan-data"]);
    let o = w.matyan("b", &b, &["sync"]);
    assert_eq!(o.code, 8, "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("ops/junk"), "{}", o.stderr);
    let v = w.json("b", &b, &["sync"]);
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], "E_REMOTE_INVALID");
    assert_eq!(v["sync"]["status"], "rejected");
    assert_eq!(v["sync"]["rejected"][0]["path"], "ops/junk");
    let d = w.matyan("b", &b, &["doctor"]);
    assert_eq!(d.code, 6, "{}", d.stdout);
    assert!(d.stdout.contains("FAIL  incoming"), "{}", d.stdout);
    let st = w.ok("b", &b, &["status"]).stdout;
    assert!(st.contains("refused"), "{st}");
    w.git(&t, &["rm", "-q", "ops/junk"]);
    w.git(&t, &["commit", "-q", "-m", "remove junk"]);
    w.git(&t, &["push", "-q", "origin", "matyan-data"]);
    w.ok("b", &b, &["sync"]);

    // Offline: exit 7, the local commit kept.
    std::fs::rename(w.root.join("code.git"), w.root.join("gone.git")).unwrap();
    w.ok("a", &a, &["create", "Two"]);
    let o = w.matyan("a", &a, &["sync"]);
    assert_eq!(o.code, 7, "{}{}", o.stdout, o.stderr);
    assert!(o.stdout.contains("committed 1 change"), "{}", o.stdout);
    let v = w.json("a", &a, &["sync"]);
    assert_eq!(v["error"]["code"], "E_SYNC");
    assert!(v["sync"]["git_stderr"].is_string());
}

#[test]
fn init_with_a_data_repo_and_dir_mode_sync() {
    let w = World::new();
    let data = w.root.join("tickets.git");
    w.git(&w.root, &["init", "-q", "--bare", data.to_str().unwrap()]);
    let loc = format!("repo:{}#web", data.display());
    let a = w.root.join("code-a");
    std::fs::create_dir_all(&a).unwrap();
    let v = w.json(
        "a",
        &a,
        &["init", "--data", &loc, "--prefix", "wb", "--project", "web"],
    );
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["data"], loc);
    assert_eq!(v["remote"], "origin");
    w.ok("a", &a, &["create", "In the data repo"]);
    let o = w.ok("a", &a, &["sync"]);
    assert!(o.stdout.contains("committed 1 change"), "{}", o.stdout);
    let tree = w.git(&data, &["ls-tree", "-r", "--name-only", "main"]);
    assert!(tree.contains("web/.gitattributes"), "{tree}");
    assert!(tree.contains("web/ops/"), "{tree}");

    // A second machine with the same pointer manifest.
    let b = w.root.join("code-b");
    std::fs::create_dir_all(&b).unwrap();
    std::fs::copy(a.join(".matyan.toml"), b.join(".matyan.toml")).unwrap();
    w.ok("b", &b, &["trust", "--yes"]);
    let list = w.json("b", &b, &["list"]);
    assert_eq!(list["tickets"][0]["title"], "In the data repo");

    let d = w.root.join("plain");
    std::fs::create_dir_all(&d).unwrap();
    w.ok("a", &d, &["init", "--data", "dir:data", "--prefix", "pl"]);
    let o = w.ok("a", &d, &["sync"]);
    assert_eq!(o.stdout, "sync: not available for dir: data\n");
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
