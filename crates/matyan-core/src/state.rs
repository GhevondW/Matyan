//! The state the fold produces (format.md section 8).
//!
//! These types are the shared vocabulary of the index, the engine and every client. The golden
//! test vectors compare a *state dump* (defined in `docs/spec/testvectors/README.md`) that is
//! derived from these types by `crate::dump`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::hlc::Hlc;
use crate::ids::{ChangeId, OpId, ReplicaId, TicketId};

/// The key of the total order of ops (format.md section 6): the change's HLC, replica and ID,
/// then the op's index in the change.
pub type OpOrderKey<'a> = (Hlc, &'a str, &'a str, u32);

/// The whole project state: every ticket that any op names (including tickets whose `create`
/// has not arrived, with `exists == false`), and the project-level state.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub tickets: BTreeMap<TicketId, TicketState>,
    pub project: ProjectState,
}

/// When and by whom something happened: an op, its HLC and its actor ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub op: OpId,
    pub hlc: Hlc,
    pub actor: String,
}

/// The value of a last-writer-wins field and the op that wrote it (format.md 8.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldValue {
    pub value: Value,
    pub op: OpId,
    pub hlc: Hlc,
    pub actor: String,
}

/// A note: a comment, handoff note, work-log entry, or a synthetic `revision` note
/// (format.md 8.4 and 8.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// The op ID, or `rev:<change ID>` for a synthetic revision note.
    pub id: String,
    pub hlc: Hlc,
    pub actor: String,
    pub kind: String,
    pub body: String,
}

/// The description text and the change that produced the current version (format.md 8.5).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Description {
    pub text: String,
    pub head: Option<ChangeId>,
}

/// The current claim on a ticket (format.md 8.6). Whether it is still valid *now* is decided at
/// query time: `now_ms < expires_ms`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    /// The holder's actor ID.
    pub holder: String,
    /// The claim op that made the holder the holder.
    pub op: OpId,
    pub since: Hlc,
    /// The change that last claimed or renewed.
    pub last_change: ChangeId,
    pub expires_ms: u64,
}

/// A claim that lost to the current holder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LostClaim {
    pub op: OpId,
    pub actor: String,
}

/// The kinds of conflict the fold records (format.md 8.7). Dependency cycles are found at query
/// time and are not stored in the fold's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictKind {
    Field,
    Desc,
    Claim,
    Delete,
    Create,
}

impl ConflictKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ConflictKind::Field => "field",
            ConflictKind::Desc => "desc",
            ConflictKind::Claim => "claim",
            ConflictKind::Delete => "delete",
            ConflictKind::Create => "create",
        }
    }
}

/// One side of a conflict.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub op: OpId,
    pub hlc: Hlc,
    pub actor: String,
    /// The value written, for kind `field` (a written `null` is `Some(Value::Null)`).
    #[serde(
        default,
        deserialize_with = "some_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub value: Option<Value>,
}

/// A present key, even `null`, is `Some`; an absent key is `None` (through `default`).
fn some_value<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

/// A semantic conflict on one ticket (format.md 8.7).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conflict {
    /// `cf-` followed by 12 hex characters.
    pub id: String,
    pub kind: ConflictKind,
    pub ticket: TicketId,
    /// The field, for kind `field`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub candidates: Vec<Candidate>,
    /// The op the fold kept.
    pub result: Option<OpId>,
    /// The op that resolved the conflict, explicitly or implicitly.
    pub resolved_by: Option<OpId>,
}

impl Conflict {
    pub fn is_resolved(&self) -> bool {
        self.resolved_by.is_some()
    }
}

/// The state of one ticket: a pure function of the ops that name it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TicketState {
    pub id: TicketId,
    /// True if at least one `create` op names the ticket.
    pub exists: bool,
    /// The first `create` in total order.
    pub created: Option<Stamp>,
    /// The replica of the first `create`'s change: with `created` it gives the op's place in the
    /// total order ([`TicketState::created_order_key`]), which orders ready work.
    #[serde(default)]
    pub created_replica: Option<ReplicaId>,
    /// The HLC of the last change (in total order) with an op naming the ticket.
    pub updated: Option<Hlc>,
    /// The actor ID of that change.
    #[serde(default)]
    pub updated_by: Option<String>,
    /// Last-writer-wins fields, known and extra: `title`, `status`, `priority`, `assignee`,
    /// `type`, `deleted`, and any other name.
    pub fields: BTreeMap<String, FieldValue>,
    /// Add-wins set fields, known and extra: `labels`, `deps`, `links`, and any other name.
    /// A field whose set is empty is absent.
    pub sets: BTreeMap<String, BTreeSet<String>>,
    pub description: Description,
    /// Notes in total order, including synthetic revision notes.
    pub notes: Vec<Note>,
    pub claim: Option<Claim>,
    pub lost_claims: Vec<LostClaim>,
    /// The conflicts the fold found (format.md 8.7), sorted by ID. Dependency cycles are not
    /// here: they are derived at query time (`crate::query::cycles`).
    pub conflicts: Vec<Conflict>,
}

impl TicketState {
    /// An empty state for a ticket no op has touched yet.
    pub fn new(id: TicketId) -> Self {
        Self {
            id,
            exists: false,
            created: None,
            created_replica: None,
            updated: None,
            updated_by: None,
            fields: BTreeMap::new(),
            sets: BTreeMap::new(),
            description: Description::default(),
            notes: Vec::new(),
            claim: None,
            lost_claims: Vec::new(),
            conflicts: Vec::new(),
        }
    }

    /// The value of a field, or `None` if it was never set.
    pub fn field(&self, name: &str) -> Option<&Value> {
        self.fields.get(name).map(|f| &f.value)
    }

    fn field_str(&self, name: &str) -> Option<&str> {
        self.field(name).and_then(Value::as_str)
    }

    pub fn title(&self) -> &str {
        self.field_str("title").unwrap_or("")
    }

    pub fn status(&self) -> Option<&str> {
        self.field_str("status")
    }

    /// The priority from 0 (most urgent) to 4; 2 if never set or not an integer. Ready work
    /// uses [`TicketState::priority_value`] instead: a ticket without a priority sorts after 4.
    pub fn priority(&self) -> i64 {
        self.priority_value().unwrap_or(2)
    }

    /// The priority, or `None` if it was never set.
    pub fn priority_value(&self) -> Option<i64> {
        self.field("priority").and_then(Value::as_i64)
    }

    /// The first `create` op's place in the total order of section 6, if the ticket exists.
    /// Without `created_replica` (a state stored by an older build) the replica sorts as `""`.
    pub fn created_order_key(&self) -> Option<OpOrderKey<'_>> {
        self.created.as_ref().map(|c| {
            (
                c.hlc,
                self.created_replica.as_ref().map_or("", ReplicaId::as_str),
                c.op.change.as_str(),
                c.op.index,
            )
        })
    }

    pub fn assignee(&self) -> Option<&str> {
        self.field_str("assignee")
    }

    pub fn ticket_type(&self) -> Option<&str> {
        self.field_str("type")
    }

    pub fn deleted(&self) -> bool {
        self.field("deleted")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// The elements of a set field (empty if absent).
    pub fn set(&self, name: &str) -> impl Iterator<Item = &str> {
        self.sets
            .get(name)
            .into_iter()
            .flatten()
            .map(String::as_str)
    }

    pub fn labels(&self) -> impl Iterator<Item = &str> {
        self.set("labels")
    }

    /// The tickets this one depends on.
    pub fn deps(&self) -> impl Iterator<Item = &str> {
        self.set("deps")
    }

    pub fn links(&self) -> impl Iterator<Item = &str> {
        self.set("links")
    }

    /// The holder's actor ID if the claim is valid at `now_ms`.
    pub fn claimed_by_at(&self, now_ms: u64) -> Option<&str> {
        self.claim
            .as_ref()
            .filter(|c| now_ms < c.expires_ms)
            .map(|c| c.holder.as_str())
    }

    /// Conflicts that are not resolved.
    pub fn open_conflicts(&self) -> impl Iterator<Item = &Conflict> {
        self.conflicts.iter().filter(|c| !c.is_resolved())
    }
}

/// The answer to an ask: the last `answer` op for it in total order (format.md 8.8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub op: OpId,
    pub hlc: Hlc,
    pub actor: String,
    pub text: String,
}

/// A question for the human (an `ask` op) and its answer, if any.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    pub id: OpId,
    pub hlc: Hlc,
    /// The replica that wrote the ask: with `hlc` and `id` it gives the total order of
    /// format.md section 6, which the inbox lists asks in. `None` only in states built before
    /// it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replica: Option<ReplicaId>,
    pub actor: String,
    pub question: String,
    pub options: Vec<String>,
    pub ticket: Option<TicketId>,
    pub answer: Option<Answer>,
}

/// Project-level state: settings, and asks with their answers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectState {
    /// Last-writer-wins per config key.
    pub config: BTreeMap<String, FieldValue>,
    /// By op ID.
    pub asks: BTreeMap<OpId, Ask>,
}

impl ProjectState {
    pub fn config(&self, key: &str) -> Option<&Value> {
        self.config.get(key).map(|f| &f.value)
    }
}
