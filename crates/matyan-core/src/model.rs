//! Changes, ops and actors (format.md sections 4.2 and 7).
//!
//! These types are for building changes and for reading their meaning. The bytes of a change
//! file stay the source of truth: unknown keys inside ops are not kept here, but they are kept in
//! the file, which is never rewritten.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::canonical::{self, CanonicalError};
use crate::hlc::Hlc;
use crate::ids::{ChangeId, OpId, ReplicaId, TicketId};

/// The change format version this crate reads and writes.
pub const FORMAT_VERSION: u32 = 1;

/// The most ops one change may hold.
pub const MAX_OPS_PER_CHANGE: usize = 1000;

/// Whether a change was made by a human or by an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    Human,
    Agent,
}

/// Who wrote a change: the provenance recorded in every change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actor {
    pub kind: ActorKind,
    pub name: String,
    pub machine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// Unknown keys, kept as they are.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Actor {
    /// The actor ID: `<machine>/<name>`, plus `#<session>` when there is a session.
    pub fn id(&self) -> String {
        match &self.session {
            Some(session) => format!("{}/{}#{}", self.machine, self.name, session),
            None => format!("{}/{}", self.machine, self.name),
        }
    }
}

/// One edit inside a change. The JSON tag is `t`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Op {
    Create {
        ticket: TicketId,
    },
    Set {
        ticket: TicketId,
        field: String,
        value: Value,
    },
    Add {
        ticket: TicketId,
        field: String,
        value: String,
    },
    Remove {
        ticket: TicketId,
        field: String,
        value: String,
    },
    Desc {
        ticket: TicketId,
        base: Option<ChangeId>,
        text: String,
    },
    Note {
        ticket: TicketId,
        kind: String,
        body: String,
    },
    Claim {
        ticket: TicketId,
        lease_s: u32,
        #[serde(default, skip_serializing_if = "is_false")]
        takeover: bool,
    },
    Release {
        ticket: TicketId,
        #[serde(default, skip_serializing_if = "is_false")]
        force: bool,
    },
    Resolve {
        ticket: TicketId,
        conflict: String,
        choice: String,
        /// The chosen candidate, when `choice` is `ours` or `theirs` (informational).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pick: Option<OpId>,
    },
    Ask {
        question: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        options: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ticket: Option<TicketId>,
    },
    Answer {
        ask: OpId,
        text: String,
    },
    Config {
        key: String,
        value: Value,
    },
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl Op {
    /// The ticket a ticket-scoped op belongs to. `ask` is a project op, even when it names a
    /// ticket as a reference, so it returns `None`.
    pub fn ticket(&self) -> Option<&TicketId> {
        match self {
            Op::Create { ticket }
            | Op::Set { ticket, .. }
            | Op::Add { ticket, .. }
            | Op::Remove { ticket, .. }
            | Op::Desc { ticket, .. }
            | Op::Note { ticket, .. }
            | Op::Claim { ticket, .. }
            | Op::Release { ticket, .. }
            | Op::Resolve { ticket, .. } => Some(ticket),
            Op::Ask { .. } | Op::Answer { .. } | Op::Config { .. } => None,
        }
    }

    /// The op type, as written in the `t` key.
    pub fn type_name(&self) -> &'static str {
        match self {
            Op::Create { .. } => "create",
            Op::Set { .. } => "set",
            Op::Add { .. } => "add",
            Op::Remove { .. } => "remove",
            Op::Desc { .. } => "desc",
            Op::Note { .. } => "note",
            Op::Claim { .. } => "claim",
            Op::Release { .. } => "release",
            Op::Resolve { .. } => "resolve",
            Op::Ask { .. } => "ask",
            Op::Answer { .. } => "answer",
            Op::Config { .. } => "config",
        }
    }
}

/// A change: 1 to 1000 ops written together, atomically, as one file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub v: u32,
    pub hlc: Hlc,
    pub replica: ReplicaId,
    pub actor: Actor,
    pub seen: BTreeMap<ReplicaId, Hlc>,
    pub ops: Vec<Op>,
    /// Unknown top-level keys, kept as they are.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Change {
    /// The change as a JSON value.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("a Change always serializes")
    }

    /// Encodes the change: its ID and the exact bytes of its file (canonical JSON plus `\n`).
    pub fn encode(&self) -> Result<EncodedChange, CanonicalError> {
        let canonical = canonical::to_canonical(&self.to_value())?;
        let id = canonical::change_id(&canonical);
        let mut bytes = canonical;
        bytes.push(b'\n');
        Ok(EncodedChange {
            id,
            bytes,
            file_name: String::new(),
        }
        .with_name(self.hlc))
    }

    /// The op ID of the op at `index`.
    pub fn op_id(id: &ChangeId, index: usize) -> OpId {
        OpId::new(id.clone(), index as u32)
    }
}

/// A change ready to be written: its ID, file name, and file bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedChange {
    pub id: ChangeId,
    /// `<YYYYMMDD>T<HHMMSSmmm>Z-<counter>-<id>.json`
    pub file_name: String,
    /// Canonical JSON followed by one line feed.
    pub bytes: Vec<u8>,
}

impl EncodedChange {
    fn with_name(mut self, hlc: Hlc) -> Self {
        self.file_name = crate::layout::file_name(hlc, &self.id);
        self
    }
}

/// A change read from disk and validated: its ID, its typed form, and its raw JSON (which keeps
/// unknown keys).
#[derive(Debug, Clone, PartialEq)]
pub struct ChangeRecord {
    pub id: ChangeId,
    pub change: Change,
    pub raw: Value,
}

impl ChangeRecord {
    /// The key of the total order of changes (format.md section 6).
    pub fn order_key(&self) -> (Hlc, &str, &str) {
        (
            self.change.hlc,
            self.change.replica.as_str(),
            self.id.as_str(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Change {
        Change {
            v: FORMAT_VERSION,
            hlc: "2026-12-20T00:01:12.004Z/0".parse().unwrap(),
            replica: ReplicaId::parse("k3m9x2q7pa").unwrap(),
            actor: Actor {
                kind: ActorKind::Agent,
                name: "claude-code".into(),
                machine: "laptop".into(),
                model: Some("claude-opus-5-5".into()),
                session: Some("s42".into()),
                extra: BTreeMap::new(),
            },
            seen: BTreeMap::from([(
                ReplicaId::parse("z81rt5c0vb").unwrap(),
                "2026-12-19T22:10:03.551Z/2".parse().unwrap(),
            )]),
            ops: vec![Op::Set {
                ticket: TicketId::parse("mt-7f3k9").unwrap(),
                field: "status".into(),
                value: json!("in_progress"),
            }],
            extra: BTreeMap::new(),
        }
    }

    #[test]
    fn encodes_the_format_md_example_byte_for_byte() {
        let enc = sample().encode().unwrap();
        let expected = r#"{"actor":{"kind":"agent","machine":"laptop","model":"claude-opus-5-5","name":"claude-code","session":"s42"},"hlc":"2026-12-20T00:01:12.004Z/0","ops":[{"field":"status","t":"set","ticket":"mt-7f3k9","value":"in_progress"}],"replica":"k3m9x2q7pa","seen":{"z81rt5c0vb":"2026-12-19T22:10:03.551Z/2"},"v":1}"#;
        assert_eq!(
            std::str::from_utf8(&enc.bytes).unwrap(),
            format!("{expected}\n")
        );
        assert_eq!(enc.id, canonical::change_id(expected.as_bytes()));
        assert_eq!(
            enc.file_name,
            format!("20261220T000112004Z-0-{}.json", enc.id)
        );
    }

    #[test]
    fn round_trips_and_keeps_unknown_top_level_keys() {
        let mut v = sample().to_value();
        v["x_future"] = json!({"a": 1});
        let back: Change = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(back.extra.get("x_future"), Some(&json!({"a": 1})));
        assert_eq!(back.to_value(), v);
    }

    #[test]
    fn actor_ids() {
        let mut a = sample().actor;
        assert_eq!(a.id(), "laptop/claude-code#s42");
        a.session = None;
        assert_eq!(a.id(), "laptop/claude-code");
    }

    #[test]
    fn optional_op_keys_are_omitted_when_default() {
        let op = Op::Claim {
            ticket: TicketId::parse("mt-7f3k9").unwrap(),
            lease_s: 1800,
            takeover: false,
        };
        assert_eq!(
            serde_json::to_value(&op).unwrap(),
            json!({"t": "claim", "ticket": "mt-7f3k9", "lease_s": 1800})
        );
        let desc = Op::Desc {
            ticket: TicketId::parse("mt-7f3k9").unwrap(),
            base: None,
            text: "x".into(),
        };
        assert_eq!(serde_json::to_value(&desc).unwrap()["base"], Value::Null);
    }
}
