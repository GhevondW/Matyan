//! Validation of change files and changes (format.md sections 4.3, 7 and 10).
//!
//! Validation is deterministic and does not depend on the clock: it looks only at a file's path
//! and bytes, so every replica agrees on which changes are valid.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::canonical::{self, CanonicalError};
use crate::ids::{self, ChangeId, TicketId};
use crate::layout;
use crate::model::{Change, ChangeRecord, FORMAT_VERSION, MAX_OPS_PER_CHANGE, Op};

/// Why a change file or a change is invalid. `code()` gives a stable snake_case code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InvalidReason {
    /// The path is not `ops/<YYYY-MM>/<stamp>-<id>.json`.
    BadPath,
    /// The bytes are not canonical JSON followed by one line feed.
    NotCanonical,
    /// The change ID in the file name is not the hash of the content.
    IdMismatch,
    /// The month directory or the name's timestamp and counter do not match the HLC.
    NameMismatch,
    /// `v` is not a version this implementation supports.
    UnsupportedVersion,
    /// A required key is missing or has the wrong type.
    Schema,
    /// An op type this version does not know.
    UnknownOp,
    /// A value breaks a rule of format.md section 7.
    BadValue,
    /// More than one `create` or `desc` for one ticket in one change, or a bad op count.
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

/// A validation failure: the reason and a human-readable detail.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}: {detail}", reason.code())]
pub struct ValidationError {
    pub reason: InvalidReason,
    pub detail: String,
}

fn invalid(reason: InvalidReason, detail: impl Into<String>) -> ValidationError {
    ValidationError {
        reason,
        detail: detail.into(),
    }
}

/// The op types of format version 1.
pub const OP_TYPES: [&str; 12] = [
    "create", "set", "add", "remove", "desc", "note", "claim", "release", "resolve", "ask",
    "answer", "config",
];

/// The maximum size of description text, note bodies (bytes).
pub const MAX_TEXT_BYTES: usize = 65_536;
/// The maximum size of an ask's question and an answer's text (bytes).
pub const MAX_SHORT_TEXT_BYTES: usize = 4096;

/// Decodes and validates one change file.
///
/// `rel_path` is the path relative to the project directory, with `/` separators:
/// `ops/<YYYY-MM>/<name>.json`.
pub fn decode_change_file(rel_path: &str, bytes: &[u8]) -> Result<ChangeRecord, ValidationError> {
    let parts: Vec<&str> = rel_path.split('/').collect();
    let (month, name) = match parts.as_slice() {
        [ops, month, name] if *ops == layout::OPS_DIR => (*month, *name),
        _ => return Err(invalid(InvalidReason::BadPath, rel_path)),
    };
    let (stamp, name_id) =
        layout::split_file_name(name).ok_or_else(|| invalid(InvalidReason::BadPath, rel_path))?;

    let (raw, canonical_bytes) = canonical::parse_file_bytes(bytes).map_err(|e| match e {
        CanonicalError::Json(d) => invalid(InvalidReason::NotCanonical, format!("not JSON: {d}")),
        other => invalid(InvalidReason::NotCanonical, other.to_string()),
    })?;
    let id = canonical::change_id(canonical_bytes);
    if id.as_str() != name_id {
        return Err(invalid(
            InvalidReason::IdMismatch,
            format!("name says {name_id}, content hashes to {id}"),
        ));
    }

    let change = decode_change_value(&raw)?;
    if change.hlc.month_dir() != month || change.hlc.file_stamp() != stamp {
        return Err(invalid(
            InvalidReason::NameMismatch,
            format!("HLC {} does not match {rel_path}", change.hlc),
        ));
    }
    Ok(ChangeRecord { id, change, raw })
}

/// Validates a change's JSON value and returns its typed form. Does not check the file name.
pub fn decode_change_value(raw: &Value) -> Result<Change, ValidationError> {
    let obj = raw
        .as_object()
        .ok_or_else(|| invalid(InvalidReason::Schema, "a change must be a JSON object"))?;
    match obj.get("v").and_then(Value::as_u64) {
        Some(v) if v == FORMAT_VERSION as u64 => {}
        Some(v) => {
            return Err(invalid(
                InvalidReason::UnsupportedVersion,
                format!("change format version {v}; this Matyan supports {FORMAT_VERSION}"),
            ));
        }
        None => return Err(invalid(InvalidReason::Schema, "`v` must be an integer")),
    }
    if let Some(ops) = obj.get("ops").and_then(Value::as_array) {
        for (i, op) in ops.iter().enumerate() {
            check_raw_op(i, op)?;
        }
    }
    let change: Change = serde_json::from_value(raw.clone())
        .map_err(|e| invalid(InvalidReason::Schema, e.to_string()))?;
    validate_change(&change)?;
    Ok(change)
}

/// Raw-level checks the typed parse cannot express precisely.
fn check_raw_op(i: usize, op: &Value) -> Result<(), ValidationError> {
    let o = op
        .as_object()
        .ok_or_else(|| invalid(InvalidReason::Schema, format!("op {i} is not an object")))?;
    let t = o
        .get("t")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(InvalidReason::Schema, format!("op {i} has no string `t`")))?;
    if !OP_TYPES.contains(&t) {
        return Err(invalid(
            InvalidReason::UnknownOp,
            format!("op {i}: unknown type {t:?}"),
        ));
    }
    // `base` is required in `desc`, even when it is null.
    if t == "desc" && !o.contains_key("base") {
        return Err(invalid(
            InvalidReason::Schema,
            format!("op {i}: `desc` needs `base`"),
        ));
    }
    Ok(())
}

fn check_label(s: &str) -> bool {
    let n = s.chars().count();
    (1..=64).contains(&n) && !s.chars().any(|c| c.is_whitespace() || c == ',')
}

fn check_actor_part(s: &str) -> bool {
    let n = s.chars().count();
    (1..=64).contains(&n) && !s.chars().any(|c| c == '/' || c == '#' || c.is_control())
}

fn check_link(s: &str) -> bool {
    match s.split_once(':') {
        Some((kind, target)) => {
            let n = target.chars().count();
            ids::is_name(kind) && (1..=200).contains(&n) && !target.chars().any(char::is_whitespace)
        }
        None => false,
    }
}

fn is_conflict_id(s: &str) -> bool {
    s.strip_prefix("cf-").is_some_and(|h| {
        h.len() == 12
            && h.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    })
}

/// Validates a typed change against format.md sections 4.2 and 7. Writers call this before
/// encoding a change; readers call it through [`decode_change_file`].
pub fn validate_change(change: &Change) -> Result<(), ValidationError> {
    let bad = |d: String| invalid(InvalidReason::BadValue, d);
    if change.v != FORMAT_VERSION {
        return Err(invalid(
            InvalidReason::UnsupportedVersion,
            format!("change format version {}", change.v),
        ));
    }
    let a = &change.actor;
    if !check_actor_part(&a.name) || !check_actor_part(&a.machine) {
        return Err(bad(
            "actor `name` and `machine` must be 1-64 chars without / # or control characters"
                .into(),
        ));
    }
    if a.model
        .as_ref()
        .is_some_and(|m| !(1..=64).contains(&m.chars().count()))
    {
        return Err(bad("actor `model` must be 1-64 chars".into()));
    }
    if a.session.as_ref().is_some_and(|s| !check_actor_part(s)) {
        return Err(bad(
            "actor `session` must be 1-64 chars without / # or control characters".into(),
        ));
    }
    if change.seen.contains_key(&change.replica) {
        return Err(bad(
            "`seen` must not contain the writer's own replica".into()
        ));
    }
    if change.ops.is_empty() || change.ops.len() > MAX_OPS_PER_CHANGE {
        return Err(invalid(
            InvalidReason::Structure,
            format!(
                "a change holds 1 to {MAX_OPS_PER_CHANGE} ops, not {}",
                change.ops.len()
            ),
        ));
    }

    let mut creates: BTreeSet<&TicketId> = BTreeSet::new();
    let mut descs: BTreeSet<&TicketId> = BTreeSet::new();
    for (i, op) in change.ops.iter().enumerate() {
        check_op(op).map_err(|e| ValidationError {
            reason: e.reason,
            detail: format!("op {i} ({}): {}", op.type_name(), e.detail),
        })?;
        match op {
            Op::Create { ticket } if !creates.insert(ticket) => {
                return Err(invalid(
                    InvalidReason::Structure,
                    format!("two `create` ops for {ticket} in one change"),
                ));
            }
            Op::Desc { ticket, .. } if !descs.insert(ticket) => {
                return Err(invalid(
                    InvalidReason::Structure,
                    format!("two `desc` ops for {ticket} in one change"),
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

fn check_op(op: &Op) -> Result<(), ValidationError> {
    let bad = |d: &str| Err(invalid(InvalidReason::BadValue, d));
    match op {
        Op::Create { .. } => Ok(()),
        Op::Set { field, value, .. } => {
            if !ids::is_name(field) {
                return bad("`field` must be a name");
            }
            let ok = match field.as_str() {
                "title" => value.as_str().is_some_and(|s| {
                    (1..=200).contains(&s.chars().count()) && !s.contains(['\n', '\r'])
                }),
                "status" | "type" => value.as_str().is_some_and(ids::is_name),
                "priority" => value.as_i64().is_some_and(|p| (0..=4).contains(&p)),
                "assignee" => {
                    value.is_null()
                        || value
                            .as_str()
                            .is_some_and(|s| (1..=64).contains(&s.chars().count()))
                }
                "deleted" => value.is_boolean(),
                _ => true,
            };
            if ok {
                Ok(())
            } else {
                bad("value breaks the rule for this field")
            }
        }
        Op::Add { field, value, .. } | Op::Remove { field, value, .. } => {
            if !ids::is_name(field) {
                return bad("`field` must be a name");
            }
            let ok = match field.as_str() {
                "labels" => check_label(value),
                "deps" => TicketId::parse(value).is_ok(),
                "links" => check_link(value),
                _ => true,
            };
            if ok {
                Ok(())
            } else {
                bad("value breaks the rule for this field")
            }
        }
        Op::Desc { text, .. } => {
            if text.len() > MAX_TEXT_BYTES {
                bad("description text is longer than 65,536 bytes")
            } else {
                Ok(())
            }
        }
        Op::Note { kind, body, .. } => {
            if !ids::is_name(kind) {
                bad("`kind` must be a name")
            } else if kind == "revision" {
                bad("note kind `revision` is reserved for synthetic notes")
            } else if body.is_empty() || body.len() > MAX_TEXT_BYTES {
                bad("`body` must be 1 to 65,536 bytes")
            } else {
                Ok(())
            }
        }
        Op::Claim { lease_s, .. } => {
            if (60..=86_400).contains(lease_s) {
                Ok(())
            } else {
                bad("`lease_s` must be 60 to 86,400")
            }
        }
        Op::Release { .. } => Ok(()),
        Op::Resolve {
            conflict, choice, ..
        } => {
            // `pick`, if present, is already a valid op ID (typed parse).
            if !is_conflict_id(conflict) {
                bad("`conflict` must be `cf-` and 12 hex characters")
            } else if !["keep", "ours", "theirs", "edit", "dismiss"].contains(&choice.as_str()) {
                bad("`choice` must be keep, ours, theirs, edit or dismiss")
            } else {
                Ok(())
            }
        }
        Op::Ask {
            question, options, ..
        } => {
            if question.is_empty() || question.len() > MAX_SHORT_TEXT_BYTES {
                bad("`question` must be 1 to 4,096 bytes")
            } else if options.len() > 10
                || options
                    .iter()
                    .any(|o| !(1..=200).contains(&o.chars().count()))
            {
                bad("`options` must be at most 10 strings of 1 to 200 characters")
            } else {
                Ok(())
            }
        }
        Op::Answer { text, .. } => {
            if text.is_empty() || text.len() > MAX_SHORT_TEXT_BYTES {
                bad("`text` must be 1 to 4,096 bytes")
            } else {
                Ok(())
            }
        }
        Op::Config { key, .. } => {
            if ids::is_config_key(key) {
                Ok(())
            } else {
                bad("`key` must be names joined by `.`")
            }
        }
    }
}

/// The change ID and relative path a valid change will be stored at.
pub fn relative_path(record: &ChangeRecord) -> String {
    layout::relative_path(record.change.hlc, &record.id)
}

/// Encodes and validates a new change: the bytes to write and the record to ingest.
pub fn encode_valid(change: &Change) -> Result<(String, Vec<u8>, ChangeRecord), ValidationError> {
    validate_change(change)?;
    let enc = change
        .encode()
        .map_err(|e| invalid(InvalidReason::NotCanonical, e.to_string()))?;
    let rel = layout::relative_path(change.hlc, &enc.id);
    let record = ChangeRecord {
        id: enc.id.clone(),
        change: change.clone(),
        raw: change.to_value(),
    };
    Ok((rel, enc.bytes, record))
}

/// For tests and tools: the change ID of a typed change.
pub fn change_id_of(change: &Change) -> Result<ChangeId, ValidationError> {
    change
        .encode()
        .map(|e| e.id)
        .map_err(|e| invalid(InvalidReason::NotCanonical, e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Actor, ActorKind};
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
        assert_eq!(
            decode_change_file(&moved, &bytes).unwrap_err().reason,
            InvalidReason::NameMismatch
        );
        assert_eq!(
            decode_change_file("ops/x.json", &bytes).unwrap_err().reason,
            InvalidReason::BadPath
        );
    }

    #[test]
    fn rules_of_section_7() {
        let bad = |op: Op| validate_change(&change(vec![op])).unwrap_err().reason;
        assert_eq!(
            bad(Op::Set {
                ticket: t(),
                field: "priority".into(),
                value: 5.into()
            }),
            InvalidReason::BadValue
        );
        assert_eq!(
            bad(Op::Claim {
                ticket: t(),
                lease_s: 10,
                takeover: false
            }),
            InvalidReason::BadValue
        );
        assert_eq!(
            bad(Op::Add {
                ticket: t(),
                field: "labels".into(),
                value: "a b".into()
            }),
            InvalidReason::BadValue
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
}
