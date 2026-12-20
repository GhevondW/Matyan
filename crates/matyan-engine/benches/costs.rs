//! The costs of runtime.md section 6 ("Costs"), measured on generated data.
//!
//! ```text
//! cargo bench -p matyan-engine --bench costs                              # 10k and 100k changes
//! MATYAN_BENCH_SIZES=10k cargo bench -p matyan-engine --bench costs       # one size
//! ```
//!
//! `MATYAN_BENCH_SIZES` is a comma-separated list of change counts (`10k`, `100k`, `2500`).
//! `MATYAN_BENCH_DIR` puts the generated projects under that directory instead of the system
//! temp dir; pick one on the disk you want to measure. The projects are deleted at the end.
//! Run without `--bench` (as `cargo test --all-targets` does), the bench makes one quick smoke
//! run at 1,000 changes.
//!
//! Timing uses `std::time::Instant` only: the project adds no dependency without the human's
//! approval, and the operations are slow enough (tens of microseconds and up) that a plain
//! median of repeated runs is accurate.
//!
//! **Data.** For N changes the bench creates a `dir:` project and writes N valid change files
//! straight into its `ops/`, encoded by `matyan_core::validate::encode_valid` (the writer's own
//! encoder and validator) but without the write path's fsyncs, so that generation is quick:
//!
//! - N/10 tickets, so 10 changes per ticket on average;
//! - four replicas (machines `laptop`, `desktop`, `ci`, `server`) with human and agent actors;
//! - wall times spread over the 365 days before yesterday: 13 month directories;
//! - change times are uniform over that span, so every month holds about as many changes;
//! - each ticket starts with a `create` change (title, status, priority, type, labels, often a
//!   description, sometimes a dependency or a link); every other change goes to a recently
//!   created ticket (one of the last 200, 80% of the time) or to any earlier one, and is one of:
//!   a comment, a handoff with a release, a claim with a status change, a status, priority,
//!   assignee, title or label change, a work-log note, or a description edit on the current
//!   head;
//! - `seen` vectors follow format.md section 6 exactly, as if every replica synced at once.
//!
//! **Runs.** Each figure is a median: 201 runs for the refresh with nothing new, 101 for the
//! view check, 31 for the listing, the ingest, the writes and `get`, and 5 rebuilds (3 above
//! 20k changes), each after a few untimed warm-up runs. The output also gives min and max.
//!
//! Every cost goes through the engine's public API, except two: the view hand-edit check runs
//! only inside other operations, so `Engine::check_view_edits` (hidden from the docs) runs it
//! alone; and the index transaction of an ingest is timed by calling `Index::ingest_and_refold`
//! directly, which is safe here because the bench is the only process.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::{Duration, Instant, UNIX_EPOCH};

use matyan_core::ids::ID_ALPHABET;
use matyan_core::model::FORMAT_VERSION;
use matyan_core::validate::encode_valid;
use matyan_core::{Actor, ActorKind, Change, ChangeId, Hlc, Op, ReplicaId, TicketId};
use matyan_engine::clock::system_now_ms;
use matyan_engine::{Engine, InitOptions, OpenOptions};
use matyan_index::{Index, IngestItem};
use matyan_store::Env;
use serde_json::Value;

const DAY_MS: u64 = 86_400_000;
/// The "racy" window of runtime.md section 6, step 2, plus a margin.
const SETTLE: Duration = Duration::from_millis(2100);

// ----- runs and statistics ----------------------------------------------------------------------

/// How many timed runs each measurement takes (after a few untimed warm-up runs).
struct Runs {
    refresh: usize,
    listing: usize,
    ingest: usize,
    write: usize,
    views: usize,
    rebuild: usize,
}

impl Runs {
    fn for_size(n: usize, smoke: bool) -> Runs {
        if smoke {
            return Runs {
                refresh: 5,
                listing: 3,
                ingest: 3,
                write: 3,
                views: 3,
                rebuild: 1,
            };
        }
        Runs {
            refresh: 201,
            listing: 31,
            ingest: 31,
            write: 31,
            views: 101,
            rebuild: if n > 20_000 { 3 } else { 5 },
        }
    }
}

#[derive(Clone, Copy)]
struct Stats {
    median: Duration,
    min: Duration,
    max: Duration,
    runs: usize,
}

fn stats(mut samples: Vec<Duration>) -> Stats {
    assert!(!samples.is_empty());
    samples.sort();
    Stats {
        median: samples[samples.len() / 2],
        min: samples[0],
        max: samples[samples.len() - 1],
        runs: samples.len(),
    }
}

/// Runs `f` `warmup` times untimed, then `runs` times; `f` returns the duration it measured.
fn sample(runs: usize, warmup: usize, mut f: impl FnMut() -> Duration) -> Stats {
    for _ in 0..warmup {
        f();
    }
    stats((0..runs).map(|_| f()).collect())
}

fn timed<T>(f: impl FnOnce() -> T) -> (Duration, T) {
    let start = Instant::now();
    let out = f();
    (start.elapsed(), out)
}

fn fmt_dur(d: Duration) -> String {
    let us = d.as_secs_f64() * 1e6;
    if us < 1000.0 {
        format!("{:.2} ms", us / 1000.0)
    } else if us < 10_000.0 {
        format!("{:.1} ms", us / 1000.0)
    } else if us < 1_000_000.0 {
        format!("{:.0} ms", us / 1000.0)
    } else {
        format!("{:.2} s", us / 1e6)
    }
}

fn fmt_count(n: usize) -> String {
    if n >= 1000 && n.is_multiple_of(1000) {
        format!("{}k", n / 1000)
    } else {
        n.to_string()
    }
}

// ----- deterministic randomness -----------------------------------------------------------------

/// SplitMix64: enough for test data, and no dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// A number in `lo..=hi`.
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi - lo + 1)
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

// ----- generated data ---------------------------------------------------------------------------

/// Words for generated text.
static WORDS: LazyLock<Vec<&str>> = LazyLock::new(|| {
    "the index refresh change ticket agent sync merge view lock write read fold status \
     claim lease replica commit branch conflict description note handoff test build fix bug \
     release check file listing directory month query schema cache error path value field \
     label priority review done next after before with without when because and or not is \
     was should must may `matyan` a of"
        .split(' ')
        .collect()
});
const LABELS: &[&str] = &[
    "area:index",
    "area:sync",
    "area:cli",
    "area:mcp",
    "area:tui",
    "perf",
    "docs",
    "good-first",
    "milestone:M1",
    "milestone:M2",
    "milestone:M3",
];
const STATUSES: &[&str] = &["todo", "in_progress", "review", "done"];
const TYPES: &[&str] = &["task", "bug", "feature", "chore"];

fn words(rng: &mut Rng, min_bytes: u64, max_bytes: u64, lines: bool) -> String {
    let target = rng.range(min_bytes, max_bytes) as usize;
    let mut s = String::with_capacity(target + 16);
    while s.len() < target {
        if !s.is_empty() {
            s.push(if lines && rng.chance(8) { '\n' } else { ' ' });
        }
        s.push_str(rng.pick(&WORDS));
    }
    s
}

fn title(rng: &mut Rng) -> String {
    let mut t = words(rng, 20, 80, false);
    t[..1].make_ascii_uppercase();
    t
}

/// The `i`-th ticket: `bn-` and five base-32 characters. An odd multiplier permutes the 25-bit
/// numbers, so the IDs are distinct and look random.
fn ticket_id(i: usize) -> TicketId {
    let mut x = (i as u64).wrapping_mul(0x01b5_3a9d) & ((1 << 25) - 1);
    let mut chars = [0u8; 5];
    for c in chars.iter_mut().rev() {
        *c = ID_ALPHABET[(x & 31) as usize];
        x >>= 5;
    }
    let suffix = std::str::from_utf8(&chars).expect("ASCII");
    TicketId::parse(&format!("bn-{suffix}")).expect("a valid ticket ID")
}

fn actor(kind: ActorKind, name: &str, machine: &str, session: Option<String>) -> Actor {
    Actor {
        kind,
        name: name.into(),
        machine: machine.into(),
        model: (kind == ActorKind::Agent && name == "claude-code")
            .then(|| "claude-opus-5-5".into()),
        session,
        extra: BTreeMap::new(),
    }
}

/// A machine: one replica, the actors that write there, and how often it writes.
struct Machine {
    replica: ReplicaId,
    name: &'static str,
    humans: &'static [&'static str],
    agents: &'static [&'static str],
    weight: u64,
}

fn machines() -> Vec<Machine> {
    fn m(
        replica: &str,
        name: &'static str,
        humans: &'static [&'static str],
        agents: &'static [&'static str],
        weight: u64,
    ) -> Machine {
        Machine {
            replica: ReplicaId::parse(replica).expect("a valid replica ID"),
            name,
            humans,
            agents,
            weight,
        }
    }
    vec![
        m("k3m9x2q7pa", "laptop", &["alice"], &["claude-code"], 45),
        m(
            "h4n2w8e6yd",
            "desktop",
            &["bob"],
            &["claude-code", "codex"],
            35,
        ),
        m("m2x8k5f0gc", "ci", &[], &["ci-bot"], 10),
        m("p7c5j0m3xs", "server", &[], &["claude-code"], 10),
    ]
}

fn pick_machine(rng: &mut Rng, machines: &[Machine]) -> usize {
    let total: u64 = machines.iter().map(|m| m.weight).sum();
    let mut x = rng.below(total);
    for (i, m) in machines.iter().enumerate() {
        if x < m.weight {
            return i;
        }
        x -= m.weight;
    }
    machines.len() - 1
}

fn pick_actor(rng: &mut Rng, m: &Machine) -> Actor {
    if !m.humans.is_empty() && rng.chance(35) {
        actor(ActorKind::Human, rng.pick(m.humans), m.name, None)
    } else {
        let session = format!("s{}", rng.below(40));
        actor(ActorKind::Agent, rng.pick(m.agents), m.name, Some(session))
    }
}

fn create_ops(rng: &mut Rng, t: &TicketId, earlier: &[TicketId]) -> Vec<Op> {
    let set = |field: &str, value: Value| Op::Set {
        ticket: t.clone(),
        field: field.into(),
        value,
    };
    let mut ops = vec![
        Op::Create { ticket: t.clone() },
        set("title", title(rng).into()),
        set("status", "todo".into()),
        set("priority", rng.below(5).into()),
        set("type", (*rng.pick(TYPES)).into()),
    ];
    for _ in 0..rng.below(3) {
        ops.push(Op::Add {
            ticket: t.clone(),
            field: "labels".into(),
            value: (*rng.pick(LABELS)).into(),
        });
    }
    if !earlier.is_empty() && rng.chance(15) {
        ops.push(Op::Add {
            ticket: t.clone(),
            field: "deps".into(),
            value: rng.pick(earlier).to_string(),
        });
    }
    if !earlier.is_empty() && rng.chance(10) {
        ops.push(Op::Add {
            ticket: t.clone(),
            field: "links".into(),
            value: format!("discovered_from:{}", rng.pick(earlier)),
        });
    }
    if rng.chance(60) {
        ops.push(Op::Desc {
            ticket: t.clone(),
            base: None,
            text: words(rng, 200, 1200, true),
        });
    }
    ops
}

fn follow_up_ops(rng: &mut Rng, t: &TicketId, head: Option<&ChangeId>) -> Vec<Op> {
    let ticket = t.clone();
    let set = |field: &str, value: Value| Op::Set {
        ticket: t.clone(),
        field: field.into(),
        value,
    };
    let note = |kind: &str, body: String| Op::Note {
        ticket: t.clone(),
        kind: kind.into(),
        body,
    };
    match rng.below(100) {
        0..25 => vec![note("comment", words(rng, 60, 500, true))],
        25..37 => vec![set("status", (*rng.pick(STATUSES)).into())],
        37..50 => vec![
            Op::Claim {
                ticket,
                lease_s: 1800,
                takeover: false,
            },
            set("status", "in_progress".into()),
        ],
        50..60 => vec![
            note("handoff", words(rng, 150, 800, true)),
            Op::Release {
                ticket,
                force: false,
            },
        ],
        60..68 => vec![Op::Desc {
            ticket,
            base: head.cloned(),
            text: words(rng, 200, 2000, true),
        }],
        68..78 => {
            let value = (*rng.pick(LABELS)).to_string();
            if rng.chance(70) {
                vec![Op::Add {
                    ticket,
                    field: "labels".into(),
                    value,
                }]
            } else {
                vec![Op::Remove {
                    ticket,
                    field: "labels".into(),
                    value,
                }]
            }
        }
        78..83 => vec![set("priority", rng.below(5).into())],
        83..88 => {
            let who: Value = if rng.chance(80) {
                (*rng.pick(&["alice", "bob", "claude-code"])).into()
            } else {
                Value::Null
            };
            vec![set("assignee", who)]
        }
        88..95 => vec![note("worklog", words(rng, 40, 200, false))],
        _ => vec![set("title", title(rng).into())],
    }
}

struct Dataset {
    tickets: Vec<TicketId>,
    months: usize,
    bytes: u64,
}

/// Writes `n` change files into `project_dir`'s `ops/`, ending a day before `now_ms`.
fn generate(project_dir: &Path, n: usize, now_ms: u64, rng: &mut Rng) -> Dataset {
    let machines = machines();
    let t_count = (n / 10).max(1);
    let tickets: Vec<TicketId> = (0..t_count).map(ticket_id).collect();
    let end = now_ms - DAY_MS;
    let start = end - 365 * DAY_MS;

    // Times are uniform over the span, so every month holds about as many changes. `t_count`
    // of them, the first included, create the next ticket; the others go to a ticket created
    // recently (one of the last 200, 80% of the time) or to any earlier one.
    let mut walls: Vec<u64> = (0..n).map(|_| rng.range(start, end)).collect();
    walls.sort_unstable();
    let mut is_create = vec![false; n];
    is_create[0] = true;
    let mut slots: Vec<usize> = (1..n).collect();
    for k in 0..t_count - 1 {
        let j = k + rng.below((slots.len() - k) as u64) as usize;
        slots.swap(k, j);
        is_create[slots[k]] = true;
    }
    let mut created = 0;
    let events: Vec<(u64, usize, u8)> = walls
        .into_iter()
        .zip(is_create)
        .map(|(wall, create)| {
            if create {
                created += 1;
                return (wall, created - 1, 0);
            }
            let recent = created.min(200) as u64;
            let i = if rng.chance(80) {
                created - 1 - rng.below(recent) as usize
            } else {
                rng.below(created as u64) as usize
            };
            (wall, i, 1)
        })
        .collect();

    let mut last_wall = 0;
    let mut replica_max: Vec<Option<Hlc>> = vec![None; machines.len()];
    let mut touched: Vec<u8> = vec![0; t_count];
    let mut head: Vec<Option<ChangeId>> = vec![None; t_count];
    let mut months = BTreeSet::new();
    let mut bytes_total = 0u64;
    for (wall, i, kind) in events {
        let wall = wall.max(last_wall + 1);
        last_wall = wall;
        let m = pick_machine(rng, &machines);
        let machine = &machines[m];
        let t = &tickets[i];
        let ops = if kind == 0 {
            create_ops(rng, t, &tickets[..i])
        } else {
            follow_up_ops(rng, t, head[i].as_ref())
        };
        let seen = machines
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != m && touched[i] & (1 << j) != 0)
            .map(|(j, other)| (other.replica.clone(), replica_max[j].expect("it wrote")))
            .collect();
        let change = Change {
            v: FORMAT_VERSION,
            hlc: Hlc::new(wall, 0),
            replica: machine.replica.clone(),
            actor: pick_actor(rng, machine),
            seen,
            ops,
            extra: BTreeMap::new(),
        };
        let (rel, bytes, record) = encode_valid(&change).expect("a valid generated change");
        if change.ops.iter().any(|o| matches!(o, Op::Desc { .. })) {
            head[i] = Some(record.id);
        }
        let path = matyan_store::fsutil::join_rel(project_dir, &rel);
        let month = change.hlc.month_dir();
        if months.insert(month) {
            std::fs::create_dir_all(path.parent().expect("a month dir")).expect("mkdir");
        }
        std::fs::write(&path, &bytes).expect("write a change file");
        bytes_total += bytes.len() as u64;
        touched[i] |= 1 << m;
        replica_max[m] = Some(change.hlc);
    }
    Dataset {
        tickets,
        months: months.len(),
        bytes: bytes_total,
    }
}

// ----- the project ------------------------------------------------------------------------------

struct Project {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    manifest: PathBuf,
    project_dir: PathBuf,
    index_path: PathBuf,
}

impl Project {
    fn new() -> Project {
        let builder = tempfile::Builder::new().prefix("matyan-costs-").tempdir_in(
            std::env::var_os("MATYAN_BENCH_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir),
        );
        let tmp = builder.expect("a temp dir");
        let base = matyan_store::fsutil::canonicalize(tmp.path()).expect("canonical");
        let root = base.join("bench");
        let home = base.join("home");
        std::fs::create_dir_all(&root).expect("mkdir");
        let mut p = Project {
            _tmp: tmp,
            manifest: root.join(".matyan.toml"),
            root,
            home,
            project_dir: PathBuf::new(),
            index_path: PathBuf::new(),
        };
        let (engine, _) = Engine::init(
            InitOptions {
                project: Some("bench".into()),
                prefix: Some("bn".into()),
                data: Some("dir:data".into()),
                dir: Some(p.root.clone()),
            },
            p.options(false),
        )
        .expect("init");
        p.project_dir = engine.locations().project_dir.clone();
        p.index_path = engine.locations().index_path();
        p
    }

    fn options(&self, views: bool) -> OpenOptions {
        let env = Env {
            matyan_home: Some(self.home.clone()),
            matyan_machine: Some("bench".into()),
            matyan_human: Some("bench".into()),
            ..Env::default()
        };
        let mut o = OpenOptions::with_env(&self.root, env);
        o.manifest = Some(self.manifest.clone());
        o.views = views;
        o.command = Some("bench".into());
        o
    }

    fn open(&self, views: bool) -> Engine {
        Engine::open(self.options(views)).expect("open")
    }
}

/// A comment by the `desktop` replica on `ticket`, as another process or a sync would bring
/// it: the next HLC after everything in the index, and the exact `seen` vector.
fn remote_comment(e: &Engine, ticket: &TicketId, rng: &mut Rng) -> (String, Vec<u8>, IngestItem) {
    let desktop = &machines()[1];
    let index = e.index();
    let hlc = Hlc::next(index.max_hlc().expect("max HLC"), system_now_ms());
    let change = Change {
        v: FORMAT_VERSION,
        hlc,
        replica: desktop.replica.clone(),
        actor: actor(ActorKind::Human, "bob", "desktop", None),
        seen: index
            .seen_vector([ticket], &desktop.replica)
            .expect("seen vector"),
        ops: vec![Op::Note {
            ticket: ticket.clone(),
            kind: "comment".into(),
            body: words(rng, 60, 500, true),
        }],
        extra: BTreeMap::new(),
    };
    let (rel, bytes, record) = encode_valid(&change).expect("a valid change");
    let item = IngestItem::new(record)
        .with_path(rel.clone())
        .with_committed(false);
    (rel, bytes, item)
}

fn mtime_ns(path: &Path) -> i64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0)
}

// ----- the measurements -------------------------------------------------------------------------

struct Report {
    n: usize,
    tickets: usize,
    months: usize,
    bytes: u64,
    generate: Duration,
    rows: Vec<(&'static str, Stats)>,
}

fn measure(n: usize, smoke: bool, rng: &mut Rng) -> Report {
    let runs = Runs::for_size(n, smoke);
    eprintln!("[{}] generating {n} changes", fmt_count(n));
    let p = Project::new();
    let (generate_time, data) = timed(|| generate(&p.project_dir, n, system_now_ms(), rng));
    let mut rows = Vec::new();
    let pick = |rng: &mut Rng| data.tickets[rng.below(data.tickets.len() as u64) as usize].clone();

    // Full rebuild: open with no index (read, validate, fold, then the first listing).
    eprintln!("[{}] full rebuild x{}", fmt_count(n), runs.rebuild);
    let mut engine = None;
    let mut rebuilds = Vec::new();
    for _ in 0..runs.rebuild {
        drop(engine.take());
        Index::remove_files(&p.index_path).expect("remove the index");
        let (d, e) = timed(|| p.open(false));
        assert_eq!(e.index().change_count().expect("count"), n as u64);
        rebuilds.push(d);
        engine = Some(e);
    }
    let mut e = engine.expect("an engine");
    let validate = sample(runs.rebuild, 0, || {
        let (d, scan) = timed(|| matyan_store::validate_all(&p.project_dir).expect("scan"));
        assert_eq!(scan.changes.len(), n);
        d
    });

    // Let the listings leave the racy window, so a refresh with nothing new lists nothing.
    std::thread::sleep(SETTLE);
    e.refresh_full().expect("refresh");

    eprintln!("[{}] refresh and listing", fmt_count(n));
    let refresh = sample(runs.refresh, 10, || {
        let (d, r) = timed(|| e.refresh().expect("refresh"));
        assert_eq!(r.ingested, 0);
        d
    });
    rows.push(("refresh", refresh));
    let listing = sample(runs.listing, 3, || {
        let (d, r) = timed(|| e.refresh_full().expect("refresh"));
        assert_eq!(r.ingested, 0);
        d
    });
    rows.push(("listing", listing));

    // Another replica's change arrives as a file: the next refresh ingests it.
    eprintln!("[{}] ingest", fmt_count(n));
    let mut file_writes = Vec::new();
    let ingest = sample(runs.ingest, 2, || {
        let t = pick(rng);
        let (rel, bytes, _) = remote_comment(&e, &t, rng);
        let (w, _) = timed(|| {
            matyan_store::changes::write_change(&p.project_dir, &rel, &bytes).expect("write")
        });
        file_writes.push(w);
        let (d, r) = timed(|| e.refresh().expect("refresh"));
        assert_eq!(r.ingested, 1);
        d
    });
    rows.push(("ingest", ingest));
    // The same, timing only the index transaction (insert, refold the ticket).
    let ingest_index = sample(runs.ingest, 2, || {
        let t = pick(rng);
        let (rel, bytes, item) = remote_comment(&e, &t, rng);
        matyan_store::changes::write_change(&p.project_dir, &rel, &bytes).expect("write");
        let item = item.with_mtime_ns(mtime_ns(&matyan_store::fsutil::join_rel(
            &p.project_dir,
            &rel,
        )));
        let index = e.index();
        let now = system_now_ms();
        let (d, r) = timed(|| {
            index
                .ingest_and_refold(
                    &[item],
                    now,
                    matyan_engine::fold::fold_ticket,
                    matyan_engine::fold::fold_project,
                )
                .expect("ingest")
        });
        assert_eq!(r.ingested.inserted.len(), 1);
        d
    });
    rows.push(("ingest_index", ingest_index));
    let r = e.refresh().expect("refresh");
    assert_eq!(r.ingested, 0, "every file was ingested already");
    rows.push(("write_change", stats(file_writes)));

    // The write path, back to back, without views.
    eprintln!("[{}] write", fmt_count(n));
    let write = sample(runs.write, 2, || {
        let t = pick(rng);
        let body = words(rng, 60, 500, true);
        let (d, r) = timed(|| e.comment(t.as_str(), &body, None).expect("comment"));
        assert!(r.write.change.is_some());
        d
    });
    rows.push(("write", write));
    // A read for comparison: `get` builds the response the write path also builds.
    let get = sample(runs.write, 2, || {
        let t = pick(rng);
        let (d, r) = timed(|| e.get(t.as_str()).expect("get"));
        assert!(matches!(r, matyan_engine::GetResult::Ticket(_)));
        d
    });
    rows.push(("get", get));
    drop(e);

    // Views: one per ticket. The check stats them all; a write with views on also regenerates
    // the ticket's view and INDEX.md.
    eprintln!("[{}] views", fmt_count(n));
    let mut ev = p.open(true);
    let report = ev.regenerate_all_views().expect("views");
    assert_eq!(report.tickets, data.tickets.len());
    let check = sample(runs.views, 5, || {
        let (d, ()) = timed(|| ev.check_view_edits());
        d
    });
    assert!(ev.take_view_reports().is_empty(), "no view was edited");
    assert!(ev.take_warnings().is_empty(), "no warning");
    rows.push(("view_check", check));
    let write_views = sample(runs.write, 2, || {
        let t = pick(rng);
        let body = words(rng, 60, 500, true);
        let (d, r) = timed(|| ev.comment(t.as_str(), &body, None).expect("comment"));
        assert!(r.write.change.is_some());
        d
    });
    rows.push(("write_views", write_views));
    drop(ev);

    rows.push(("rebuild", stats(rebuilds)));
    rows.push(("validate", validate));
    Report {
        n,
        tickets: data.tickets.len(),
        months: data.months,
        bytes: data.bytes,
        generate: generate_time,
        rows,
    }
}

// ----- output -----------------------------------------------------------------------------------

/// Table rows: the key of the measurement and its label.
const ROWS: &[(&str, &str)] = &[
    ("refresh", "Refresh, nothing new"),
    ("listing", "Full listing (safety net)"),
    (
        "ingest",
        "Ingesting one change and refolding its ticket (a refresh that finds one new file)",
    ),
    (
        "ingest_index",
        "  of which the index transaction (insert, refold)",
    ),
    ("write", "Write path (`comment`, views off, back to back)"),
    (
        "write_change",
        "  of which the atomic file write (two fsyncs)",
    ),
    (
        "write_views",
        "Write path with views (the ticket's view and INDEX.md)",
    ),
    ("get", "Reading one ticket (`get`, views off)"),
    (
        "view_check",
        "View hand-edit check (stat only), one view per ticket",
    ),
    (
        "rebuild",
        "Full rebuild (open with no index: read, validate, fold)",
    ),
    ("validate", "  of which reading and validating every file"),
];

fn command_output(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !s.is_empty()).then_some(s)
}

fn print(reports: &[Report]) {
    let cpu = command_output("sysctl", &["-n", "machdep.cpu.brand_string"]);
    let os = command_output("sw_vers", &["-productVersion"]).map(|v| format!("macOS {v}"));
    println!();
    println!(
        "Machine: {}, {} ({}).",
        cpu.as_deref().unwrap_or("unknown CPU"),
        os.as_deref().unwrap_or(std::env::consts::OS),
        std::env::consts::ARCH
    );
    for r in reports {
        println!(
            "{} changes: {} tickets, {} month directories, {:.1} MB of change files, generated \
             in {}.",
            fmt_count(r.n),
            r.tickets,
            r.months,
            r.bytes as f64 / 1e6,
            fmt_dur(r.generate)
        );
    }
    println!();
    print!("| Operation |");
    for r in reports {
        print!(" {} changes |", fmt_count(r.n));
    }
    println!();
    print!("|---|");
    for _ in reports {
        print!("---|");
    }
    println!();
    for (key, label) in ROWS {
        print!("| {label} |");
        for r in reports {
            let s = r.rows.iter().find(|(k, _)| k == key).expect("measured").1;
            if *key == "view_check" {
                print!(" {} ({} views) |", fmt_dur(s.median), fmt_count(r.tickets));
            } else {
                print!(" {} |", fmt_dur(s.median));
            }
        }
        println!();
    }
    println!();
    println!("Medians. Spread (min / median / max, runs):");
    println!();
    for r in reports {
        for (key, label) in ROWS {
            let s = r.rows.iter().find(|(k, _)| k == key).expect("measured").1;
            println!(
                "- {} {}: {} / {} / {}, {} runs",
                fmt_count(r.n),
                label.trim(),
                fmt_dur(s.min),
                fmt_dur(s.median),
                fmt_dur(s.max),
                s.runs
            );
        }
    }
}

fn parse_size(s: &str) -> usize {
    let s = s.trim().to_ascii_lowercase();
    let (digits, factor) = match s.strip_suffix('k') {
        Some(d) => (d, 1000),
        None => (s.as_str(), 1),
    };
    let n: usize = digits
        .parse()
        .unwrap_or_else(|_| panic!("MATYAN_BENCH_SIZES: {s:?} is not a count"));
    assert!(n * factor >= 10, "MATYAN_BENCH_SIZES: at least 10 changes");
    n * factor
}

fn main() {
    // `cargo bench` passes `--bench`; `cargo test --all-targets` runs this without it.
    let smoke = !std::env::args().any(|a| a == "--bench");
    let sizes: Vec<usize> = match std::env::var("MATYAN_BENCH_SIZES") {
        Ok(s) if !s.trim().is_empty() => s.split(',').map(parse_size).collect(),
        _ if smoke => vec![1000],
        _ => vec![10_000, 100_000],
    };
    let mut rng = Rng(0x6d61_7479_616e);
    let reports: Vec<Report> = sizes.iter().map(|&n| measure(n, smoke, &mut rng)).collect();
    print(&reports);
}
