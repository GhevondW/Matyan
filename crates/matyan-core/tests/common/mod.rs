//! Shared helpers of the integration tests: vector files, a seeded RNG, an incremental index
//! (what a real index does: refold only the tickets a new change touches) and a JSON diff.

#![allow(dead_code)] // each test binary uses a different subset

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use matyan_core::fold::{fold_project_refs, fold_ticket_refs, tickets_of};
use matyan_core::{ChangeId, ChangeRecord, ProjectState, State, TicketId, TicketState};
use serde_json::Value;

/// `docs/spec/testvectors/`, or `MATYAN_TESTVECTORS` if set.
pub fn vectors_dir() -> PathBuf {
    match std::env::var_os("MATYAN_TESTVECTORS") {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/spec/testvectors"),
    }
}

/// A vector file as JSON.
pub fn load(rel: &str) -> Value {
    let path = vectors_dir().join(rel);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
}

/// The `cases` of a vector file.
pub fn cases(rel: &str) -> Vec<Value> {
    load(rel)["cases"]
        .as_array()
        .unwrap_or_else(|| panic!("{rel} has no cases"))
        .clone()
}

/// Every `*.json` file of a vector directory, sorted, as paths relative to the vector dir.
pub fn files_in(dir: &str) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(vectors_dir().join(dir))
        .unwrap_or_else(|e| panic!("list {dir}: {e}"))
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".json"))
        .map(|n| format!("{dir}/{n}"))
        .collect();
    out.sort();
    out
}

/// The bytes of a case: `text_key` as UTF-8, or `hex_key` as hex.
pub fn bytes_of(case: &Value, text_key: &str, hex_key: &str) -> Vec<u8> {
    if let Some(s) = case.get(text_key).and_then(Value::as_str) {
        return s.as_bytes().to_vec();
    }
    let hex = case[hex_key]
        .as_str()
        .unwrap_or_else(|| panic!("case has neither {text_key} nor {hex_key}: {case}"));
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

pub fn name(case: &Value) -> String {
    case["name"].as_str().unwrap_or("?").to_string()
}

/// The canonical JSON text of a value.
pub fn canon(v: &Value) -> String {
    matyan_core::canonical::to_canonical_string(v).expect("canonical")
}

// --------------------------------------------------------------------- RNG

/// SplitMix64: small, seeded, good enough for shuffles.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Uniform in `0..n` (n > 0).
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.below(i + 1);
            items.swap(i, j);
        }
    }
}

// ------------------------------------------------------------------- index

/// An incremental index: ingest changes in any order (duplicates ignored) and refold only the
/// tickets they touch, and the project state if a project op arrived.
#[derive(Default)]
pub struct Index {
    ids: HashSet<ChangeId>,
    changes: Vec<ChangeRecord>,
    by_ticket: BTreeMap<TicketId, Vec<usize>>,
    project_changes: Vec<usize>,
    tickets: BTreeMap<TicketId, TicketState>,
    project: ProjectState,
    /// How many ticket refolds ran (to check that refolds stay local).
    pub refolds: usize,
}

impl Index {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds changes and refolds what they touch. Returns the tickets refolded.
    pub fn ingest(&mut self, recs: &[ChangeRecord]) -> BTreeSet<TicketId> {
        let mut touched: BTreeSet<TicketId> = BTreeSet::new();
        let mut project = false;
        for rec in recs {
            if !self.ids.insert(rec.id.clone()) {
                continue;
            }
            let i = self.changes.len();
            self.changes.push(rec.clone());
            for t in tickets_of(rec) {
                self.by_ticket.entry(t.clone()).or_default().push(i);
                touched.insert(t.clone());
            }
            if matyan_core::fold::has_project_ops(rec) {
                self.project_changes.push(i);
                project = true;
            }
        }
        for t in &touched {
            let recs: Vec<&ChangeRecord> = self.by_ticket[t]
                .iter()
                .map(|&i| &self.changes[i])
                .collect();
            self.tickets.insert(t.clone(), fold_ticket_refs(t, &recs));
            self.refolds += 1;
        }
        if project {
            let recs: Vec<&ChangeRecord> = self
                .project_changes
                .iter()
                .map(|&i| &self.changes[i])
                .collect();
            self.project = fold_project_refs(&recs);
        }
        touched
    }

    pub fn changes(&self) -> &[ChangeRecord] {
        &self.changes
    }

    pub fn state(&self) -> State {
        State {
            tickets: self.tickets.clone(),
            project: self.project.clone(),
        }
    }
}

// -------------------------------------------------------------------- diff

/// The JSON pointers where two values differ, with both values (cut to 200 characters).
pub fn json_diff(expected: &Value, actual: &Value) -> Vec<String> {
    let mut out = Vec::new();
    diff_at("", expected, actual, &mut out);
    out
}

fn short(v: Option<&Value>) -> String {
    match v {
        None => "(absent)".into(),
        Some(v) => {
            let s = canon(v);
            if s.chars().count() > 200 {
                format!("{}…", s.chars().take(200).collect::<String>())
            } else {
                s
            }
        }
    }
}

fn diff_at(at: &str, e: &Value, a: &Value, out: &mut Vec<String>) {
    match (e, a) {
        (Value::Object(me), Value::Object(ma)) => {
            let keys: BTreeSet<&String> = me.keys().chain(ma.keys()).collect();
            for k in keys {
                let p = format!("{at}/{k}");
                match (me.get(k), ma.get(k)) {
                    (Some(x), Some(y)) => diff_at(&p, x, y, out),
                    (x, y) => out.push(format!("{p}: expected {} got {}", short(x), short(y))),
                }
            }
        }
        (Value::Array(ve), Value::Array(va)) if ve.len() == va.len() => {
            for (i, (x, y)) in ve.iter().zip(va).enumerate() {
                diff_at(&format!("{at}/{i}"), x, y, out);
            }
        }
        _ if e == a => {}
        _ => out.push(format!(
            "{}: expected {} got {}",
            if at.is_empty() { "/" } else { at },
            short(Some(e)),
            short(Some(a))
        )),
    }
}

/// Panics with every failure, if there are any.
pub fn report(category: &str, checked: usize, failures: &[String]) {
    eprintln!(
        "{category}: {checked} cases checked, {} failed",
        failures.len()
    );
    if !failures.is_empty() {
        panic!(
            "{} of {checked} {category} cases failed:\n\n{}",
            failures.len(),
            failures.join("\n\n")
        );
    }
}
