//! Validation of change files and changes (format.md sections 3, 4.3, 6, 7 and 10).
//!
//! Validation is deterministic and does not depend on the clock: it looks only at a file's path
//! and bytes, so every replica agrees on which changes are valid. The reason codes, their order
//! and the JSON pointers are those of `docs/spec/testvectors/validation/`.
//!
//! Checks run in this order, and the first failure wins:
//!
//! 1. `bad_path`: the path alone (section 3); detail `path` or `name`;
//! 2. `not_canonical`: the bytes are canonical JSON plus one line feed (4.1, 4.3); detail is the
//!    canonical error code;
//! 3. `id_mismatch`: the name's ID is the change ID (4.3);
//! 4. `unsupported_version`: `v` is 1 (a missing or non-integer `v` is `schema`);
//! 5. `schema`, `unknown_op`, `structure`: sections 4.2, 6 and 7, key by key;
//! 6. `name_mismatch`: the name and the month directory agree with `hlc`; detail `name_hlc` or
//!    `dir_month`.

use std::collections::BTreeSet;
use std::fmt;

use serde_json::{Map, Value};

use crate::canonical;
use crate::hlc::Hlc;
use crate::ids::{self, ChangeId, OpId, TicketId};
use crate::layout;
use crate::model::{Change, ChangeRecord, FORMAT_VERSION, MAX_OPS_PER_CHANGE};

/// Why a change file or a change is invalid. `code()` gives the stable snake_case code of the
/// test vectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InvalidReason {
    /// The path is not `ops/<YYYY-MM>/<YYYYMMDD>T<HHMMSSmmm>Z-<counter>-<id>.json`.
    BadPath,
    /// The bytes are not canonical JSON followed by one line feed.
    NotCanonical,
    /// The change ID in the file name is not the hash of the content.
    IdMismatch,
    /// The month directory or the name's timestamp and counter do not match the HLC.
    NameMismatch,
    /// `v` is an integer other than 1.
    UnsupportedVersion,
    /// Any other rule of sections 4.2, 6 and 7 (a missing key, a wrong type, a value out of
    /// range, the shape of a well-known config value).
    Schema,
    /// An op type this version does not know.
    UnknownOp,
    /// Not produced by this crate's validation, which reports every value rule as
    /// [`InvalidReason::Schema`] like the test vectors do. Kept so that callers that match on
    /// it, or use it for their own value checks, still compile. Its code is `bad_value`; the
    /// test-vector harness maps it to `schema`.
    BadValue,
    /// A change with 0 or more than 1000 ops, or a second `create` or `desc` for one ticket.
    Structure,
}

impl InvalidReason {
    pub fn code(&self) -> &'static str {
        match self {
            InvalidReason::BadPath => "bad_path",
            InvalidReason::NotCanonical => "not_canonical",
            InvalidReason::IdMismatch => "id_mismatch",
            InvalidReason::NameMismatch => "name_mismatch",
            InvalidReason::UnsupportedVersion => "unsupported_version",
            InvalidReason::Schema => "schema",
            InvalidReason::UnknownOp => "unknown_op",
            InvalidReason::BadValue => "bad_value",
            InvalidReason::Structure => "structure",
        }
    }
}

/// A validation failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError {
    pub reason: InvalidReason,
    /// A human-readable explanation.
    pub detail: String,
    /// The finer code of the test vectors' `detail`: `path` or `name` for `bad_path`, the
    /// canonical error code for `not_canonical`, `name_hlc` or `dir_month` for
    /// `name_mismatch`; `None` otherwise.
    pub detail_code: Option<&'static str>,
    /// A JSON pointer (RFC 6901) into the change object, for content errors.
    pub at: Option<String>,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reason.code())?;
        if let Some(code) = self.detail_code {
            write!(f, "/{code}")?;
        }
        if let Some(at) = &self.at {
            write!(f, " at {at:?}")?;
        }
        write!(f, ": {}", self.detail)
    }
}

impl std::error::Error for ValidationError {}

fn invalid(reason: InvalidReason, detail: impl Into<String>) -> ValidationError {
    ValidationError {
        reason,
        detail: detail.into(),
        detail_code: None,
        at: None,
    }
}

fn with_code(mut e: ValidationError, code: &'static str) -> ValidationError {
    e.detail_code = Some(code);
    e
}

fn at(reason: InvalidReason, at: &str, detail: impl Into<String>) -> ValidationError {
    ValidationError {
        reason,
        detail: detail.into(),
        detail_code: None,
        at: Some(at.to_string()),
    }
}

/// A `schema` failure at a JSON pointer.
fn fail<T>(ptr: &str, detail: impl Into<String>) -> Result<T, ValidationError> {
    Err(at(InvalidReason::Schema, ptr, detail))
}

/// The op types of format version 1.
pub const OP_TYPES: [&str; 12] = [
    "create", "set", "add", "remove", "desc", "note", "claim", "release", "resolve", "ask",
    "answer", "config",
];
/// The ticket-scoped op types (they have a `ticket`).
pub const TICKET_OPS: [&str; 9] = [
    "create", "set", "add", "remove", "desc", "note", "claim", "release", "resolve",
];
/// The well-known last-writer-wins fields, which `add` and `remove` must not name.
pub const LWW_FIELDS: [&str; 6] = ["title", "status", "priority", "assignee", "type", "deleted"];
/// The well-known set fields, which `set` must not name.
pub const SET_FIELDS: [&str; 3] = ["labels", "deps", "links"];
/// The status categories (format.md section 9).
pub const CATEGORIES: [&str; 6] = ["todo", "active", "blocked", "review", "done", "cancelled"];
/// The choices of a `resolve` op.
pub const CHOICES: [&str; 5] = ["keep", "ours", "theirs", "edit", "dismiss"];

/// The maximum size of description text, note bodies (bytes).
pub const MAX_TEXT_BYTES: usize = 65_536;
/// The maximum size of an ask's question and an answer's text (bytes).
pub const MAX_SHORT_TEXT_BYTES: usize = 4096;

// ------------------------------------------------------------------- paths

/// What a path under the project directory is, for the validation of `ops/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    /// A path that must be a valid change file.
    Change,
    /// Not a change file: outside `ops/` (the root `.gitattributes`, reserved names), or a name
    /// under `ops/` that begins with `.` (temporary files, section 3). Validation of `ops/`
    /// skips these; the merge rule of section 10 is separate.
    Ignored,
}

/// The parts of a valid change file path.
struct ChangePath<'a> {
    month: &'a str,
    name: &'a str,
    name_id: &'a str,
}

/// Classifies a path relative to the project directory (with `/`). Fails with `bad_path` for a
/// path under `ops/` that cannot be a change file.
pub fn classify_path(rel_path: &str) -> Result<PathKind, ValidationError> {
    split_path(rel_path).map(|p| match p {
        Some(_) => PathKind::Change,
        None => PathKind::Ignored,
    })
}

fn split_path(rel_path: &str) -> Result<Option<ChangePath<'_>>, ValidationError> {
    let seg: Vec<&str> = rel_path.split('/').collect();
    if seg[0] != layout::OPS_DIR || seg[1..].iter().any(|s| s.starts_with('.')) {
        return Ok(None);
    }
    let bad = |code, what: String| with_code(invalid(InvalidReason::BadPath, what), code);
    if seg.len() != 3 || !is_month_dir(seg[1]) {
        return Err(bad("path", format!("not ops/<YYYY-MM>/<file>: {rel_path}")));
    }
    let name_id = file_name_id(seg[2]).ok_or_else(|| {
        bad(
            "name",
            format!(
                "not <YYYYMMDD>T<HHMMSSmmm>Z-<counter>-<id>.json: {}",
                seg[2]
            ),
        )
    })?;
    Ok(Some(ChangePath {
        month: seg[1],
        name: seg[2],
        name_id,
    }))
}

/// `[0-9]{4}-[0-9]{2}`.
fn is_month_dir(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 7
        && b[4] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || c.is_ascii_digit())
}

/// `[0-9]{8}T[0-9]{9}Z-(0|[1-9][0-9]*)-[0-9a-f]{32}\.json`: returns the ID part.
fn file_name_id(name: &str) -> Option<&str> {
    let stem = name.strip_suffix(".json")?;
    let b = stem.as_bytes();
    if b.len() < 8 + 1 + 9 + 2 + 1 + 1 + 32
        || !b[..8].iter().all(u8::is_ascii_digit)
        || b[8] != b'T'
        || !b[9..18].iter().all(u8::is_ascii_digit)
        || &b[18..20] != b"Z-"
    {
        return None;
    }
    let (counter, id) = stem[20..].split_once('-')?;
    let counter_ok = counter == "0"
        || (!counter.is_empty()
            && !counter.starts_with('0')
            && counter.bytes().all(|c| c.is_ascii_digit()));
    let id_ok = id.len() == 32
        && id
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
    (counter_ok && id_ok).then_some(id)
}

// ------------------------------------------------------------------- files

/// Decodes and validates one change file.
///
/// `rel_path` is the path relative to the project directory, with `/` separators:
/// `ops/<YYYY-MM>/<name>.json`. A path that [`classify_path`] calls [`PathKind::Ignored`] is not
/// a change file and fails with `bad_path`.
pub fn decode_change_file(rel_path: &str, bytes: &[u8]) -> Result<ChangeRecord, ValidationError> {
    let path = split_path(rel_path)?.ok_or_else(|| {
        with_code(
            invalid(
                InvalidReason::BadPath,
                format!("not a change file path: {rel_path}"),
            ),
            "path",
        )
    })?;

    let (raw, canonical_bytes) = canonical::parse_file_bytes(bytes).map_err(|e| {
        let code = e.code();
        with_code(invalid(InvalidReason::NotCanonical, e.to_string()), code)
    })?;
    let id = canonical::change_id(canonical_bytes);
    if id.as_str() != path.name_id {
        return Err(invalid(
            InvalidReason::IdMismatch,
            format!("name has {}, change ID is {id}", path.name_id),
        ));
    }

    let change = decode_change_value(&raw)?;
    if layout::file_name(change.hlc, &id) != path.name {
        return Err(with_code(
            invalid(
                InvalidReason::NameMismatch,
                format!("name timestamp/counter do not match hlc {}", change.hlc),
            ),
            "name_hlc",
        ));
    }
    if change.hlc.month_dir() != path.month {
        return Err(with_code(
            invalid(
                InvalidReason::NameMismatch,
                format!("directory {} does not match hlc {}", path.month, change.hlc),
            ),
            "dir_month",
        ));
    }
    Ok(ChangeRecord { id, change, raw })
}

/// Validates a change's JSON value (steps 4 and 5) and returns its typed form. Does not look at
/// a path or at the bytes.
pub fn decode_change_value(raw: &Value) -> Result<Change, ValidationError> {
    let obj = match raw.as_object() {
        Some(obj) => obj,
        None => return fail("", "a change is an object"),
    };
    let v = match obj.get("v") {
        Some(v) if is_int(v) => v,
        _ => return fail("/v", "v is a required integer"),
    };
    // An integer above i64::MAX (possible in a value that did not come from the canonical
    // parser) is just another unsupported version.
    if v.as_i64() != Some(i64::from(FORMAT_VERSION)) {
        return Err(at(
            InvalidReason::UnsupportedVersion,
            "/v",
            format!("change format version {v}; this Matyan supports {FORMAT_VERSION}"),
        ));
    }
    check_change_object(obj)?;
    check_one_create_one_desc(obj)?;
    serde_json::from_value(raw.clone()).map_err(|e| at(InvalidReason::Schema, "", e.to_string()))
}

/// Validates a typed change against sections 4.1, 4.2, 5, 6 and 7, exactly as a reader would.
/// Writers call this (or [`encode_valid`]) before encoding a change.
pub fn validate_change(change: &Change) -> Result<(), ValidationError> {
    check_hlc_ranges(change)?;
    let raw = change.to_value();
    canonical::check_value(&raw).map_err(not_canonical)?;
    decode_change_value(&raw).map(|_| ())
}

/// Section 5: the change's own HLC and every `seen` HLC are in range. The text form of an HLC
/// clamps a wall time after 9999-12-31, so a typed change is checked before it is serialized.
fn check_hlc_ranges(change: &Change) -> Result<(), ValidationError> {
    if !change.hlc.is_valid() {
        return fail("/hlc", "the HLC is after 9999-12-31");
    }
    for (replica, hlc) in &change.seen {
        if !hlc.is_valid() {
            return fail(
                &ptr("/seen", replica.as_str()),
                "the HLC is after 9999-12-31",
            );
        }
    }
    Ok(())
}

fn not_canonical(e: canonical::CanonicalError) -> ValidationError {
    let code = e.code();
    with_code(invalid(InvalidReason::NotCanonical, e.to_string()), code)
}

/// The relative path a valid change is stored at.
pub fn relative_path(record: &ChangeRecord) -> String {
    layout::relative_path(record.change.hlc, &record.id)
}

/// Encodes and validates a new change: its relative path, the bytes to write and the record to
/// ingest. The bytes go through [`decode_change_file`], so a writer never writes a change that
/// a reader would refuse.
pub fn encode_valid(change: &Change) -> Result<(String, Vec<u8>, ChangeRecord), ValidationError> {
    check_hlc_ranges(change)?;
    let raw = change.to_value();
    let mut bytes = canonical::to_canonical(&raw).map_err(not_canonical)?;
    let id = canonical::change_id(&bytes);
    bytes.push(b'\n');
    let rel = layout::relative_path(change.hlc, &id);
    let record = decode_change_file(&rel, &bytes)?;
    Ok((rel, bytes, record))
}

/// For tests and tools: the change ID of a typed change.
pub fn change_id_of(change: &Change) -> Result<ChangeId, ValidationError> {
    change
        .encode()
        .map(|e| e.id)
        .map_err(|e| invalid(InvalidReason::NotCanonical, e.to_string()))
}

// ------------------------------------------------- sections 4.2, 6 and 7

fn is_int(v: &Value) -> bool {
    v.as_i64().is_some() || v.as_u64().is_some()
}

/// Appends one reference token to a JSON pointer (RFC 6901 escaping).
fn ptr(base: &str, token: &str) -> String {
    let mut out = String::with_capacity(base.len() + token.len() + 1);
    out.push_str(base);
    out.push('/');
    for c in token.chars() {
        match c {
            '~' => out.push_str("~0"),
            '/' => out.push_str("~1"),
            c => out.push(c),
        }
    }
    out
}

fn is_control(c: char) -> bool {
    c.is_control() // general category Cc: U+0000–U+001F and U+007F–U+009F
}

/// A string of `min..=max` characters (Unicode scalar values).
fn string_chars<'v>(
    v: &'v Value,
    at: &str,
    min: usize,
    max: Option<usize>,
) -> Result<&'v str, ValidationError> {
    let s = match v.as_str() {
        Some(s) => s,
        None => return fail(at, "must be a string"),
    };
    let n = s.chars().count();
    if n < min {
        return fail(at, format!("shorter than {min} characters"));
    }
    if let Some(max) = max
        && n > max
    {
        return fail(at, format!("longer than {max} characters"));
    }
    Ok(s)
}

/// A string of `min..=max` UTF-8 bytes.
fn string_bytes<'v>(
    v: &'v Value,
    at: &str,
    min: usize,
    max: usize,
) -> Result<&'v str, ValidationError> {
    let s = match v.as_str() {
        Some(s) => s,
        None => return fail(at, "must be a string"),
    };
    if s.len() < min {
        return fail(at, format!("shorter than {min} bytes"));
    }
    if s.len() > max {
        return fail(at, format!("longer than {max} bytes"));
    }
    Ok(s)
}

fn pattern<'v>(
    v: &'v Value,
    check: fn(&str) -> bool,
    at: &str,
    what: &str,
) -> Result<&'v str, ValidationError> {
    match v.as_str() {
        Some(s) if check(s) => Ok(s),
        _ => fail(at, format!("must be {what}")),
    }
}

fn boolean(v: &Value, at: &str) -> Result<(), ValidationError> {
    if v.is_boolean() {
        Ok(())
    } else {
        fail(at, "must be a boolean")
    }
}

fn int_range(v: &Value, lo: i64, hi: i64, at: &str) -> Result<(), ValidationError> {
    match v.as_i64() {
        Some(n) if (lo..=hi).contains(&n) => Ok(()),
        _ => fail(at, format!("must be an integer from {lo} to {hi}")),
    }
}

/// 1–64 characters, no `/`, `#` or control characters (section 4.2).
fn actor_text(v: &Value, at: &str) -> Result<(), ValidationError> {
    let s = string_chars(v, at, 1, Some(64))?;
    if s.chars().any(|c| c == '/' || c == '#' || is_control(c)) {
        return fail(at, "must not contain '/', '#' or control characters");
    }
    Ok(())
}

fn is_replica_id(s: &str) -> bool {
    (4..=32).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

fn is_ticket_id(s: &str) -> bool {
    TicketId::parse(s).is_ok()
}

fn is_change_id(s: &str) -> bool {
    ChangeId::parse(s).is_ok()
}

fn is_op_id(s: &str) -> bool {
    s.parse::<OpId>().is_ok()
}

fn parse_hlc(v: &Value, at: &str) -> Result<Hlc, ValidationError> {
    match v.as_str() {
        Some(s) => s
            .parse()
            .or_else(|e: crate::hlc::HlcParseError| fail(at, e.to_string())),
        None => fail(at, "an HLC is a string"),
    }
}

fn check_change_object(obj: &Map<String, Value>) -> Result<(), ValidationError> {
    for key in ["hlc", "replica", "actor", "seen", "ops"] {
        if !obj.contains_key(key) {
            return fail(&ptr("", key), "required key is missing");
        }
    }
    let own_hlc = parse_hlc(&obj["hlc"], "/hlc")?;
    let replica = pattern(&obj["replica"], is_replica_id, "/replica", "a replica ID")?;

    let actor = match obj["actor"].as_object() {
        Some(a) => a,
        None => return fail("/actor", "must be an object"),
    };
    for key in ["kind", "name", "machine"] {
        if !actor.contains_key(key) {
            return fail(&ptr("/actor", key), "required key is missing");
        }
    }
    if !matches!(actor["kind"].as_str(), Some("human" | "agent")) {
        return fail("/actor/kind", "must be 'human' or 'agent'");
    }
    actor_text(&actor["name"], "/actor/name")?;
    actor_text(&actor["machine"], "/actor/machine")?;
    if let Some(model) = actor.get("model") {
        string_chars(model, "/actor/model", 1, Some(64))?;
    }
    if let Some(session) = actor.get("session") {
        actor_text(session, "/actor/session")?;
    }
    if let Some(via) = actor.get("via") {
        pattern(via, ids::is_name, "/actor/via", "a name")?;
    }

    check_seen(&obj["seen"], replica, own_hlc)?;

    let ops = match obj["ops"].as_array() {
        Some(ops) => ops,
        None => return fail("/ops", "must be an array"),
    };
    if ops.is_empty() || ops.len() > MAX_OPS_PER_CHANGE {
        return Err(at(
            InvalidReason::Structure,
            "/ops",
            format!(
                "a change holds 1 to {MAX_OPS_PER_CHANGE} ops, not {}",
                ops.len()
            ),
        ));
    }
    for (i, op) in ops.iter().enumerate() {
        check_op(op, &format!("/ops/{i}"))?;
    }
    Ok(())
}

/// Section 6: keys are other replicas; values are HLCs less than the change's own.
fn check_seen(seen: &Value, own_replica: &str, own_hlc: Hlc) -> Result<(), ValidationError> {
    let seen = match seen.as_object() {
        Some(s) => s,
        None => return fail("/seen", "must be an object"),
    };
    let mut keys: Vec<&String> = seen.keys().collect();
    keys.sort_unstable();
    for r in keys {
        let p = ptr("/seen", r);
        if !is_replica_id(r) {
            return fail(&p, "must be keyed by replica IDs");
        }
        if r == own_replica {
            return fail(&p, "the writer's own replica must not appear in seen");
        }
        let h = parse_hlc(&seen[r.as_str()], &p)?;
        if h >= own_hlc {
            return fail(&p, "a seen HLC must be less than the change's own hlc");
        }
    }
    Ok(())
}

fn check_op(op: &Value, at: &str) -> Result<(), ValidationError> {
    let o = match op.as_object() {
        Some(o) => o,
        None => return fail(at, "an op is an object"),
    };
    let t = match o.get("t") {
        None => return fail(&ptr(at, "t"), "required key is missing"),
        Some(Value::String(t)) => t.as_str(),
        Some(_) => return fail(&ptr(at, "t"), "must be a string"),
    };
    if !OP_TYPES.contains(&t) {
        return Err(self::at(
            InvalidReason::UnknownOp,
            &ptr(at, "t"),
            format!("unknown op type {t:?} (invalid in version 1)"),
        ));
    }
    let need = |key: &str| -> Result<&Value, ValidationError> {
        match o.get(key) {
            Some(v) => Ok(v),
            None => fail(&ptr(at, key), "required key is missing"),
        }
    };

    if TICKET_OPS.contains(&t) {
        pattern(
            need("ticket")?,
            is_ticket_id,
            &ptr(at, "ticket"),
            "a ticket ID",
        )?;
    } else if t != "ask" && o.contains_key("ticket") {
        return fail(&ptr(at, "ticket"), "a project op has no ticket");
    }

    match t {
        "set" => {
            let field = pattern(need("field")?, ids::is_name, &ptr(at, "field"), "a name")?;
            if SET_FIELDS.contains(&field) {
                return fail(
                    &ptr(at, "field"),
                    format!("{field} is a set field: use add/remove"),
                );
            }
            check_set_value(field, need("value")?, &ptr(at, "value"))?;
        }
        "add" | "remove" => {
            let field = pattern(need("field")?, ids::is_name, &ptr(at, "field"), "a name")?;
            if LWW_FIELDS.contains(&field) {
                return fail(
                    &ptr(at, "field"),
                    format!("{field} is a last-writer-wins field: use set"),
                );
            }
            check_set_element(field, need("value")?, &ptr(at, "value"))?;
        }
        "desc" => {
            let base = need("base")?;
            if !base.is_null() {
                pattern(base, is_change_id, &ptr(at, "base"), "a change ID or null")?;
            }
            string_bytes(need("text")?, &ptr(at, "text"), 0, MAX_TEXT_BYTES)?;
        }
        "note" => {
            let kind = pattern(need("kind")?, ids::is_name, &ptr(at, "kind"), "a name")?;
            if kind == "revision" {
                return fail(
                    &ptr(at, "kind"),
                    "kind revision is reserved for synthetic notes (8.5)",
                );
            }
            string_bytes(need("body")?, &ptr(at, "body"), 1, MAX_TEXT_BYTES)?;
        }
        "claim" => {
            int_range(need("lease_s")?, 60, 86_400, &ptr(at, "lease_s"))?;
            if let Some(v) = o.get("takeover") {
                boolean(v, &ptr(at, "takeover"))?;
            }
        }
        "release" => {
            if let Some(v) = o.get("force") {
                boolean(v, &ptr(at, "force"))?;
            }
        }
        "resolve" => {
            pattern(
                need("conflict")?,
                ids::is_conflict_id,
                &ptr(at, "conflict"),
                "a conflict ID",
            )?;
            if !matches!(need("choice")?.as_str(), Some(c) if CHOICES.contains(&c)) {
                return fail(
                    &ptr(at, "choice"),
                    format!("must be one of {}", CHOICES.join(", ")),
                );
            }
            if let Some(pick) = o.get("pick") {
                pattern(pick, is_op_id, &ptr(at, "pick"), "an op ID")?;
            }
        }
        "ask" => {
            string_bytes(
                need("question")?,
                &ptr(at, "question"),
                1,
                MAX_SHORT_TEXT_BYTES,
            )?;
            if let Some(options) = o.get("options") {
                let p = ptr(at, "options");
                let list = match options.as_array() {
                    Some(l) if l.len() <= 10 => l,
                    _ => return fail(&p, "must be an array of 0 to 10 strings"),
                };
                for (j, opt) in list.iter().enumerate() {
                    string_chars(opt, &format!("{p}/{j}"), 1, Some(200))?;
                }
            }
            if let Some(ticket) = o.get("ticket") {
                pattern(ticket, is_ticket_id, &ptr(at, "ticket"), "a ticket ID")?;
            }
        }
        "answer" => {
            pattern(need("ask")?, is_op_id, &ptr(at, "ask"), "an op ID")?;
            string_bytes(need("text")?, &ptr(at, "text"), 1, MAX_SHORT_TEXT_BYTES)?;
        }
        "config" => {
            let key = pattern(
                need("key")?,
                ids::is_config_key,
                &ptr(at, "key"),
                "a config key",
            )?;
            check_config_value(key, need("value")?, &ptr(at, "value"))?;
        }
        _ => {} // create
    }
    Ok(())
}

/// Section 7, `set` fields.
fn check_set_value(field: &str, v: &Value, at: &str) -> Result<(), ValidationError> {
    match field {
        "title" => {
            let s = string_chars(v, at, 1, Some(200))?;
            if s.contains(['\n', '\r']) {
                return fail(at, "a title has no line breaks");
            }
        }
        "status" | "type" => {
            pattern(v, ids::is_name, at, "a name")?;
        }
        "priority" => int_range(v, 0, 4, at)?,
        "assignee" => {
            if !v.is_null() {
                string_chars(v, at, 1, Some(64))?;
            }
        }
        "deleted" => boolean(v, at)?,
        _ => {} // any other name: any JSON value
    }
    Ok(())
}

fn no_whitespace(s: &str, at: &str) -> Result<(), ValidationError> {
    // `char::is_whitespace` is the Unicode White_Space property (format.md section 7).
    if s.chars().any(char::is_whitespace) {
        return fail(at, "must not contain whitespace");
    }
    Ok(())
}

/// Section 7, `add`/`remove` fields.
fn check_set_element(field: &str, v: &Value, at: &str) -> Result<(), ValidationError> {
    match field {
        "labels" => {
            let s = string_chars(v, at, 1, Some(64))?;
            no_whitespace(s, at)?;
            if s.contains(',') {
                return fail(at, "a label has no ','");
            }
        }
        "deps" => {
            pattern(v, is_ticket_id, at, "a ticket ID")?;
        }
        "links" => {
            let (kind, target) = match v.as_str().and_then(|s| s.split_once(':')) {
                Some(parts) => parts,
                None => return fail(at, "a link is <kind>:<target>"),
            };
            if !ids::is_name(kind) {
                return fail(at, "must be a link whose kind is a name");
            }
            let n = target.chars().count();
            if !(1..=200).contains(&n) {
                return fail(at, "a link target has 1 to 200 characters");
            }
            no_whitespace(target, at)?;
        }
        _ => {
            string_chars(v, at, 0, None)?; // any other name: any string
        }
    }
    Ok(())
}

/// Section 7, `config`: the keys of section 9 have the shapes given there, or `null` (the
/// default); status names are unique.
fn check_config_value(key: &str, v: &Value, at: &str) -> Result<(), ValidationError> {
    if v.is_null() {
        return Ok(());
    }
    match key {
        "statuses" => {
            let list = match v.as_array() {
                Some(l) => l,
                None => return fail(at, "statuses is an array"),
            };
            let mut names = BTreeSet::new();
            for (j, s) in list.iter().enumerate() {
                let sat = format!("{at}/{j}");
                let s = match s.as_object() {
                    Some(s) if s.contains_key("name") && s.contains_key("category") => s,
                    _ => return fail(&sat, "a status is {name, category}"),
                };
                let name = pattern(&s["name"], ids::is_name, &format!("{sat}/name"), "a name")?;
                if !matches!(s["category"].as_str(), Some(c) if CATEGORIES.contains(&c)) {
                    return fail(
                        &format!("{sat}/category"),
                        format!("must be one of {}", CATEGORIES.join(", ")),
                    );
                }
                if !names.insert(name) {
                    return fail(&format!("{sat}/name"), "duplicate status name");
                }
            }
        }
        "default_status" => {
            pattern(v, ids::is_name, at, "a status name")?;
        }
        "human_only" => {
            let list = match v.as_array() {
                Some(l) => l,
                None => return fail(at, "human_only is an array of status names"),
            };
            for (j, s) in list.iter().enumerate() {
                pattern(s, ids::is_name, &format!("{at}/{j}"), "a status name")?;
            }
        }
        "lease_s" => int_range(v, 60, 86_400, at)?,
        "sync_before_claim" => boolean(v, at)?,
        "context" => {
            string_chars(v, at, 0, None)?;
        }
        _ => {} // unknown keys: any JSON
    }
    Ok(())
}

/// Section 7: within one change, at most one `create` and one `desc` per ticket.
fn check_one_create_one_desc(obj: &Map<String, Value>) -> Result<(), ValidationError> {
    let mut seen: BTreeSet<(&str, &str)> = BTreeSet::new();
    for (i, op) in obj["ops"].as_array().into_iter().flatten().enumerate() {
        let t = op["t"].as_str().unwrap_or("");
        if t == "create" || t == "desc" {
            let ticket = op["ticket"].as_str().unwrap_or("");
            if !seen.insert((t, ticket)) {
                return Err(at(
                    InvalidReason::Structure,
                    &format!("/ops/{i}"),
                    format!("second {t} for {ticket} in one change"),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Actor, ActorKind, Op};
    use std::collections::BTreeMap;

    fn change(ops: Vec<Op>) -> Change {
        Change {
            v: 1,
            hlc: "2026-12-20T00:01:12.004Z/0".parse().unwrap(),
            replica: "k3m9x2q7pa".parse().unwrap(),
            actor: Actor {
                kind: ActorKind::Human,
                name: "ghevond".into(),
                machine: "laptop".into(),
                model: None,
                session: None,
                extra: BTreeMap::new(),
            },
            seen: BTreeMap::new(),
            ops,
            extra: BTreeMap::new(),
        }
    }

    fn t() -> TicketId {
        "mt-7f3k9".parse().unwrap()
    }

    #[test]
    fn a_written_change_reads_back() {
        let c = change(vec![
            Op::Create { ticket: t() },
            Op::Set {
                ticket: t(),
                field: "title".into(),
                value: "Fold engine".into(),
            },
        ]);
        let (rel, bytes, record) = encode_valid(&c).unwrap();
        let back = decode_change_file(&rel, &bytes).unwrap();
        assert_eq!(back.id, record.id);
        assert_eq!(back.change, c);
        assert_eq!(record.change, c);
    }

    #[test]
    fn tampering_is_detected() {
        let c = change(vec![Op::Create { ticket: t() }]);
        let (rel, bytes, _) = encode_valid(&c).unwrap();
        let mut edited = String::from_utf8(bytes.clone())
            .unwrap()
            .replace("laptop", "lapton");
        assert_eq!(
            decode_change_file(&rel, edited.as_bytes())
                .unwrap_err()
                .reason,
            InvalidReason::IdMismatch
        );
        edited = String::from_utf8(bytes.clone())
            .unwrap()
            .replace("\n", "\r\n");
        assert_eq!(
            decode_change_file(&rel, edited.as_bytes())
                .unwrap_err()
                .reason,
            InvalidReason::NotCanonical
        );
        let moved = rel.replace("2026-12", "2026-11");
        let err = decode_change_file(&moved, &bytes).unwrap_err();
        assert_eq!(err.reason, InvalidReason::NameMismatch);
        assert_eq!(err.detail_code, Some("dir_month"));
        assert_eq!(
            decode_change_file("ops/x.json", &bytes).unwrap_err().reason,
            InvalidReason::BadPath
        );
        assert_eq!(
            classify_path("ops/2026-12/.x.json.tmp"),
            Ok(PathKind::Ignored)
        );
        assert_eq!(classify_path(".gitattributes"), Ok(PathKind::Ignored));
        assert_eq!(classify_path(&rel), Ok(PathKind::Change));
    }

    #[test]
    fn rules_of_section_7() {
        let bad = |op: Op| validate_change(&change(vec![op])).unwrap_err();
        let e = bad(Op::Set {
            ticket: t(),
            field: "priority".into(),
            value: 5.into(),
        });
        assert_eq!(e.reason, InvalidReason::Schema);
        assert_eq!(e.at.as_deref(), Some("/ops/0/value"));
        assert_eq!(
            bad(Op::Claim {
                ticket: t(),
                lease_s: 10,
                takeover: false
            })
            .reason,
            InvalidReason::Schema
        );
        assert_eq!(
            bad(Op::Add {
                ticket: t(),
                field: "labels".into(),
                value: "a b".into()
            })
            .reason,
            InvalidReason::Schema
        );
        assert_eq!(
            validate_change(&change(vec![
                Op::Create { ticket: t() },
                Op::Create { ticket: t() }
            ]))
            .unwrap_err()
            .reason,
            InvalidReason::Structure
        );
        assert_eq!(
            validate_change(&change(vec![])).unwrap_err().reason,
            InvalidReason::Structure
        );
        // Unknown set fields are allowed and folded generically.
        assert!(
            validate_change(&change(vec![Op::Set {
                ticket: t(),
                field: "estimate".into(),
                value: serde_json::json!({"h": 3})
            }]))
            .is_ok()
        );
    }

    #[test]
    fn unknown_op_types_and_versions() {
        let mut v = change(vec![Op::Create { ticket: t() }]).to_value();
        v["ops"][0]["t"] = "teleport".into();
        assert_eq!(
            decode_change_value(&v).unwrap_err().reason,
            InvalidReason::UnknownOp
        );
        let mut v2 = change(vec![Op::Create { ticket: t() }]).to_value();
        v2["v"] = 2.into();
        assert_eq!(
            decode_change_value(&v2).unwrap_err().reason,
            InvalidReason::UnsupportedVersion
        );
        let mut v3 = change(vec![Op::Desc {
            ticket: t(),
            base: None,
            text: "x".into(),
        }])
        .to_value();
        v3["ops"][0].as_object_mut().unwrap().remove("base");
        assert_eq!(
            decode_change_value(&v3).unwrap_err().reason,
            InvalidReason::Schema
        );
    }

    #[test]
    fn a_version_above_i64_max_is_unsupported_not_a_panic() {
        // A value not from the canonical parser (the index reads stored JSON with serde_json)
        // may hold an integer above i64::MAX.
        let mut v4 = change(vec![Op::Create { ticket: t() }]).to_value();
        v4["v"] = u64::MAX.into();
        assert_eq!(
            decode_change_value(&v4).unwrap_err().reason,
            InvalidReason::UnsupportedVersion
        );
    }

    #[test]
    fn typed_changes_are_checked_like_the_bytes_a_reader_gets() {
        let float = change(vec![Op::Set {
            ticket: t(),
            field: "estimate".into(),
            value: serde_json::json!(1.5),
        }]);
        let e = validate_change(&float).unwrap_err();
        assert_eq!(e.reason, InvalidReason::NotCanonical);
        assert_eq!(e.detail_code, Some("number"));
        let key = change(vec![Op::Set {
            ticket: t(),
            field: "estimate".into(),
            value: serde_json::json!({"é": 1}),
        }]);
        assert_eq!(validate_change(&key).unwrap_err().detail_code, Some("key"));
    }

    #[test]
    fn typed_changes_with_an_hlc_past_9999_are_refused() {
        // The text form clamps a wall time after 9999-12-31: refuse it before serializing.
        let mut late = change(vec![Op::Create { ticket: t() }]);
        late.hlc = Hlc::new(crate::hlc::MAX_WALL_MS + 1, 0);
        let e = validate_change(&late).unwrap_err();
        assert_eq!(
            (e.reason, e.at.as_deref()),
            (InvalidReason::Schema, Some("/hlc"))
        );
        let mut seen = change(vec![Op::Create { ticket: t() }]);
        seen.hlc = Hlc::new(crate::hlc::MAX_WALL_MS, 100);
        seen.seen.insert(
            "z81rt5c0vb".parse().unwrap(),
            Hlc::new(crate::hlc::MAX_WALL_MS + 5, 3),
        );
        for e in [
            validate_change(&seen).unwrap_err(),
            encode_valid(&seen).unwrap_err(),
        ] {
            assert_eq!(
                (e.reason, e.at.as_deref()),
                (InvalidReason::Schema, Some("/seen/z81rt5c0vb"))
            );
        }
    }
}
