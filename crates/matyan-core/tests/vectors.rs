//! Runs every golden test vector of `docs/spec/testvectors/`, by the harness rules of its
//! README: `canonical`, `hlc`, `change-id`, `validation`, `merge3`, `fold` and `query`.

mod common;

use std::cmp::Ordering;

use common::{Index, Rng, bytes_of, canon, cases, files_in, json_diff, load, name, report};
use matyan_core::canonical::{self, to_canonical_string};
use matyan_core::dump::{dump_cycles, dump_inbox, dump_state};
use matyan_core::fold::{conflict_id, fold, fold_refs, fold_ticket};
use matyan_core::merge3::merge3;
use matyan_core::query::{self, Settings, cycle_id};
use matyan_core::validate::{self, PathKind, classify_path, decode_change_file};
use matyan_core::{ChangeRecord, Hlc, InvalidReason, layout};
use serde_json::{Value, json};

// ---------------------------------------------------------------- canonical

#[test]
fn canonical_accept() {
    let mut failures = Vec::new();
    let all = cases("canonical/accept.json");
    for case in &all {
        let input = bytes_of(case, "input", "input_hex");
        let want = case["canonical"].as_str().unwrap();
        match canonical::parse(&input).and_then(|v| to_canonical_string(&v)) {
            Ok(got) if got == want => {
                let is_canonical = input == want.as_bytes();
                if Some(is_canonical) != case["input_is_canonical"].as_bool() {
                    failures.push(format!("{}: input_is_canonical mismatch", name(case)));
                }
            }
            Ok(got) => failures.push(format!("{}: expected {want:?} got {got:?}", name(case))),
            Err(e) => failures.push(format!("{}: rejected: {e}", name(case))),
        }
    }
    report("canonical/accept", all.len(), &failures);
}

#[test]
fn canonical_reject() {
    let mut failures = Vec::new();
    let all = cases("canonical/reject.json");
    for case in &all {
        let input = bytes_of(case, "input", "input_hex");
        let want = case["error"].as_str().unwrap();
        match canonical::parse(&input) {
            Ok(v) => failures.push(format!("{}: accepted as {v}", name(case))),
            Err(e) if e.code() == want => {}
            Err(e) => failures.push(format!(
                "{}: expected {want} got {} ({e})",
                name(case),
                e.code()
            )),
        }
    }
    report("canonical/reject", all.len(), &failures);
}

// ---------------------------------------------------------------------- hlc

#[test]
fn hlc_vectors() {
    let mut failures = Vec::new();
    let mut checked = 0;

    for case in cases("hlc/parse.json") {
        checked += 1;
        let text = case["text"].as_str().unwrap();
        let want = Hlc::new(
            case["wall"].as_u64().unwrap(),
            case["counter"].as_u64().unwrap() as u32,
        );
        match text.parse::<Hlc>() {
            Ok(h) if h == want && h.to_string() == text => {}
            other => failures.push(format!("parse {text}: got {other:?}, want {want:?}")),
        }
    }
    for case in cases("hlc/invalid.json") {
        checked += 1;
        let text = case["text"].as_str().unwrap();
        if let Ok(h) = text.parse::<Hlc>() {
            failures.push(format!("{}: {text:?} parsed as {h:?}", name(&case)));
        }
    }
    for case in cases("hlc/format-invalid.json") {
        checked += 1;
        let (w, c) = (
            case["wall"].as_i64().unwrap(),
            case["counter"].as_i64().unwrap(),
        );
        if let Ok(h) = Hlc::checked(w, c) {
            failures.push(format!("{}: constructed {h:?}", name(&case)));
        }
    }
    for case in cases("hlc/order.json") {
        checked += 1;
        let a: Hlc = case["a"].as_str().unwrap().parse().unwrap();
        let b: Hlc = case["b"].as_str().unwrap().parse().unwrap();
        let want = match case["cmp"].as_i64().unwrap() {
            -1 => Ordering::Less,
            0 => Ordering::Equal,
            _ => Ordering::Greater,
        };
        if a.cmp(&b) != want {
            failures.push(format!("order {a} vs {b}: want {want:?}"));
        }
    }
    for case in cases("hlc/generate.json") {
        checked += 1;
        let last = case["last"].as_str().map(|s| s.parse::<Hlc>().unwrap());
        let got = Hlc::generate(last, case["now_ms"].as_u64().unwrap());
        let want: Hlc = case["hlc"].as_str().unwrap().parse().unwrap();
        if got != Ok(want) {
            failures.push(format!("{}: got {got:?} want {want}", name(&case)));
        }
    }
    report("hlc", checked, &failures);
}

// ---------------------------------------------------------------- change-id

#[test]
fn change_id_vectors() {
    let mut failures = Vec::new();
    let mut checked = 0;
    for case in cases("change-id/change-id.json") {
        checked += 1;
        let text = canon(&case["change"]);
        let id = canonical::change_id(text.as_bytes());
        let hlc: Hlc = case["change"]["hlc"].as_str().unwrap().parse().unwrap();
        let path = layout::relative_path(hlc, &id);
        if text != case["canonical"].as_str().unwrap()
            || id.as_str() != case["id"].as_str().unwrap()
            || path != case["path"].as_str().unwrap()
        {
            failures.push(format!("{}: got {text} {id} {path}", name(&case)));
        }
        let bytes = format!("{text}\n");
        if let Err(e) = decode_change_file(&path, bytes.as_bytes()) {
            failures.push(format!("{}: not valid: {e}", name(&case)));
        }
    }
    let file = load("change-id/conflict-id.json");
    for case in file["cases"].as_array().unwrap() {
        checked += 1;
        let cands: Vec<&str> = case["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c.as_str().unwrap())
            .collect();
        let (kind, ticket) = (
            case["kind"].as_str().unwrap(),
            case["ticket"].as_str().unwrap(),
        );
        let field = case["field"].as_str();
        let hashed = canon(&json!([kind, ticket, field, cands]));
        let id = conflict_id(kind, ticket, field, &cands);
        if hashed != case["hashed"].as_str().unwrap() || id != case["id"].as_str().unwrap() {
            failures.push(format!("conflict {kind} {ticket}: got {hashed} {id}"));
        }
    }
    for case in file["cycles"].as_array().unwrap() {
        checked += 1;
        let members: Vec<&str> = case["members"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c.as_str().unwrap())
            .collect();
        let mut sorted = members.clone();
        sorted.sort_unstable();
        let hashed = canon(&json!(["cycle", sorted]));
        let id = cycle_id(&members);
        if hashed != case["hashed"].as_str().unwrap() || id != case["id"].as_str().unwrap() {
            failures.push(format!("cycle {members:?}: got {hashed} {id}"));
        }
    }
    report("change-id", checked, &failures);
}

// --------------------------------------------------------------- validation

/// The reason code the vectors use: the Rust core's `bad_value` is the vectors' `schema`.
fn vector_code(reason: InvalidReason) -> &'static str {
    match reason {
        InvalidReason::BadValue => "schema",
        r => r.code(),
    }
}

#[test]
fn validation_valid() {
    let mut failures = Vec::new();
    let all = cases("validation/valid.json");
    for case in &all {
        let path = case["path"].as_str().unwrap();
        let bytes = bytes_of(case, "text", "hex");
        match decode_change_file(path, &bytes) {
            Ok(rec) if rec.id.as_str() == case["id"].as_str().unwrap() => {
                // A writer re-encoding the typed change gets the same bytes, unless the file
                // has unknown keys inside ops (kept in the raw JSON, not in the typed form).
                if let Ok((p, b, _)) = validate::encode_valid(&rec.change)
                    && b == bytes
                    && p != path
                {
                    failures.push(format!("{}: re-encoded at {p}", name(case)));
                }
                if classify_path(path) != Ok(PathKind::Change) {
                    failures.push(format!("{}: path not classified as a change", name(case)));
                }
            }
            Ok(rec) => failures.push(format!("{}: id {}", name(case), rec.id)),
            Err(e) => failures.push(format!("{}: rejected: {e}", name(case))),
        }
    }
    report("validation/valid", all.len(), &failures);
}

#[test]
fn validation_invalid() {
    let mut failures = Vec::new();
    let all = cases("validation/invalid.json");
    for case in &all {
        let path = case["path"].as_str().unwrap();
        let bytes = bytes_of(case, "text", "hex");
        let want = (
            case["reason"].as_str().unwrap(),
            case["detail"].as_str(),
            case["at"].as_str(),
        );
        match decode_change_file(path, &bytes) {
            Ok(_) => failures.push(format!("{}: accepted", name(case))),
            Err(e) => {
                let got = (vector_code(e.reason), e.detail_code, e.at.as_deref());
                if got != want {
                    failures.push(format!(
                        "{}: expected (reason, detail, at) {want:?}, got {got:?}: {e}",
                        name(case)
                    ));
                }
            }
        }
    }
    report("validation/invalid", all.len(), &failures);
}

#[test]
fn validation_ignored() {
    let mut failures = Vec::new();
    let all = cases("validation/ignored.json");
    for case in &all {
        let path = case["path"].as_str().unwrap();
        if classify_path(path) != Ok(PathKind::Ignored) {
            failures.push(format!("{}: {path} is not ignored", name(case)));
        }
    }
    report("validation/ignored", all.len(), &failures);
}

// ------------------------------------------------------------------- merge3

/// A cost-bound text: a list of segments, each a string or `{"seq": [a, b]}` for the lines
/// `"a\n"` .. `"b-1\n"`.
fn expand(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(segments) => segments.iter().map(expand).collect(),
        Value::Object(o) => {
            let seq = o["seq"].as_array().unwrap();
            let (a, b) = (seq[0].as_u64().unwrap(), seq[1].as_u64().unwrap());
            (a..b).map(|n| format!("{n}\n")).collect()
        }
        _ => panic!("bad segment {v}"),
    }
}

#[test]
fn merge3_vectors() {
    let mut failures = Vec::new();
    let mut checked = 0;
    for file in ["merge3/merge3.json", "merge3/cost-bound.json"] {
        for case in cases(file) {
            checked += 1;
            let (base, ours, theirs) = (
                expand(&case["base"]),
                expand(&case["ours"]),
                expand(&case["theirs"]),
            );
            let want = (expand(&case["result"]), case["overlap"].as_bool().unwrap());
            let got = merge3(&base, &ours, &theirs);
            if got != want {
                failures.push(format!(
                    "{file} {}: expected {:?} got {:?}",
                    name(&case),
                    (want.0.chars().take(200).collect::<String>(), want.1),
                    (got.0.chars().take(200).collect::<String>(), got.1)
                ));
            }
        }
    }
    report("merge3", checked, &failures);
}

// --------------------------------------------------------------------- fold

/// Loads and validates the changes of a fold or query vector (harness rule 1).
fn load_changes(vector: &Value, failures: &mut Vec<String>) -> Vec<ChangeRecord> {
    let mut out = Vec::new();
    for c in vector["changes"].as_array().unwrap() {
        let path = c["path"].as_str().unwrap();
        let bytes = format!("{}\n", canon(&c["change"]));
        match decode_change_file(path, bytes.as_bytes()) {
            Ok(rec) if rec.id.as_str() == c["id"].as_str().unwrap() => out.push(rec),
            Ok(rec) => failures.push(format!("{path}: change ID {}", rec.id)),
            Err(e) => failures.push(format!("{path}: invalid: {e}")),
        }
    }
    out
}

fn check_dump(what: &str, expect: &Value, state: &matyan_core::State, failures: &mut Vec<String>) {
    let got = dump_state(state);
    if canon(&got) != canon(expect) {
        let diff = json_diff(expect, &got);
        failures.push(format!("{what}:\n  {}", diff.join("\n  ")));
    }
}

fn index_of(changes: &[ChangeRecord], order: &[usize], one_at_a_time: bool) -> Index {
    let mut ix = Index::new();
    if one_at_a_time {
        for &i in order {
            ix.ingest(std::slice::from_ref(&changes[i]));
        }
    } else {
        let batch: Vec<ChangeRecord> = order.iter().map(|&i| changes[i].clone()).collect();
        ix.ingest(&batch);
    }
    ix
}

/// Harness rules 2 and 3 for one set of changes.
fn check_fold_orders(
    label: &str,
    changes: &[ChangeRecord],
    expect: &Value,
    seed: u64,
    failures: &mut Vec<String>,
) -> usize {
    let n = changes.len();
    let mut runs = 0;
    // The batch fold, in the given order, reversed, and with every change twice.
    check_dump(
        &format!("{label}: given order"),
        expect,
        &fold(changes),
        failures,
    );
    let reversed: Vec<ChangeRecord> = changes.iter().rev().cloned().collect();
    check_dump(
        &format!("{label}: reversed"),
        expect,
        &fold(&reversed),
        failures,
    );
    let doubled: Vec<&ChangeRecord> = changes.iter().chain(changes).collect();
    check_dump(
        &format!("{label}: duplicates"),
        expect,
        &fold_refs(&doubled),
        failures,
    );
    runs += 3;
    // Per ticket, from every change (not only the ones that touch it).
    let whole = fold(changes);
    for (id, t) in &whole.tickets {
        if &fold_ticket(id, changes) != t {
            failures.push(format!("{label}: fold_ticket({id}) differs from fold"));
        }
    }
    // One at a time through the incremental index: given, reverse, 24 shuffles.
    let mut rng = Rng::new(seed);
    let given: Vec<usize> = (0..n).collect();
    let mut orders = vec![given.clone(), given.iter().rev().copied().collect()];
    for _ in 0..24 {
        let mut o = given.clone();
        rng.shuffle(&mut o);
        orders.push(o);
    }
    for (k, order) in orders.iter().enumerate() {
        let ix = index_of(changes, order, true);
        check_dump(
            &format!("{label}: index, order #{k}"),
            expect,
            &ix.state(),
            failures,
        );
        runs += 1;
    }
    // Random partitions into 2 to 4 parts, folded apart, then joined in random order.
    if n >= 2 {
        for k in 0..8 {
            let parts = 2 + rng.below(3);
            let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); parts];
            for i in 0..n {
                buckets[rng.below(parts)].push(i);
            }
            let mut indexes: Vec<Index> = buckets
                .iter()
                .map(|b| {
                    let mut o = b.clone();
                    rng.shuffle(&mut o);
                    index_of(changes, &o, k % 2 == 0)
                })
                .collect();
            let target = rng.below(parts);
            let mut others: Vec<usize> = (0..parts).filter(|&p| p != target).collect();
            rng.shuffle(&mut others);
            let mut into = std::mem::take(&mut indexes[target]);
            for p in others {
                let part: Vec<ChangeRecord> = indexes[p].changes().to_vec();
                into.ingest(&part);
            }
            check_dump(
                &format!("{label}: partition #{k} into {parts}"),
                expect,
                &into.state(),
                failures,
            );
            runs += 1;
        }
    }
    runs
}

#[test]
fn fold_vectors() {
    let mut failures = Vec::new();
    let files = files_in("fold");
    assert!(!files.is_empty(), "no fold vectors found");
    let mut runs = 0;
    for (i, file) in files.iter().enumerate() {
        let v = load(file);
        let mut local = Vec::new();
        let changes = load_changes(&v, &mut local);
        runs += check_fold_orders(file, &changes, &v["expect"], 0x5eed + i as u64, &mut local);
        if !local.is_empty() {
            let n = local.len();
            local.truncate(3);
            failures.push(format!(
                "{file}: {n} runs differ; the first:\n{}",
                local.join("\n")
            ));
        }
    }
    eprintln!("fold: {} vectors, {runs} folds compared", files.len());
    report("fold", files.len(), &failures);
}

// -------------------------------------------------------------------- query

#[test]
fn query_vectors() {
    let mut failures = Vec::new();
    let files = files_in("query");
    assert!(!files.is_empty(), "no query vectors found");
    let mut queries = 0;
    for file in &files {
        let v = load(file);
        let changes = load_changes(&v, &mut failures);
        let state = fold(&changes);
        let settings = Settings::from_project(&state.project);
        for q in v["queries"].as_array().unwrap() {
            queries += 1;
            let got = match q["q"].as_str().unwrap() {
                "next" => {
                    let ready = query::next_ready(
                        &state,
                        &settings,
                        q["now_ms"].as_u64().unwrap(),
                        q["actor"].as_str().unwrap(),
                    );
                    json!(ready.iter().map(|t| t.as_str()).collect::<Vec<_>>())
                }
                "inbox" => dump_inbox(&query::inbox(&state, &settings)),
                "cycles" => dump_cycles(&query::cycles(&state)),
                other => panic!("{file}: unknown query {other}"),
            };
            if canon(&got) != canon(&q["expect"]) {
                failures.push(format!(
                    "{file} {}: expected {} got {}",
                    canon(&json!({"q": q["q"], "now_ms": q["now_ms"], "actor": q["actor"]})),
                    canon(&q["expect"]),
                    canon(&got)
                ));
            }
        }
    }
    eprintln!("query: {} vectors, {queries} queries", files.len());
    report("query", queries, &failures);
}
