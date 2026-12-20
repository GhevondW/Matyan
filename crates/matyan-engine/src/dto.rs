//! The typed results of the engine's reads and writes. They serialize to exactly the JSON
//! objects of cli.md section 5.2 (`matyan ... --json`), and they are the plain structs the
//! MCP formatter and the TUI read from.
//!
//! Stability (cli.md 5.1): every key is always present; absent values are `null`, empty lists
//! `[]`. Lists of strings are sorted by byte value unless said otherwise.

use std::collections::BTreeMap;

use matyan_core::query::Category;
use serde::Serialize;
use serde_json::Value;

/// When and by whom.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StampDto {
    /// HLC text, `2026-12-20T08:41:02.117Z/0`.
    pub hlc: String,
    /// Actor ID.
    pub actor: String,
}

/// The fold's holder of a ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClaimDto {
    pub actor: String,
    /// HLC text of the claim.
    pub since: String,
    /// When the lease ends (the earlier of the fold's expiry and the local bound), RFC 3339 UTC.
    pub expires: String,
    /// The lease has not run out.
    pub active: bool,
    /// [`ClaimDto::expires`] in milliseconds since the Unix epoch (not in cli.md; additive).
    pub expires_ms: u64,
}

/// A ticket (cli.md section 5.2, "Ticket").
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Ticket {
    pub id: String,
    pub title: String,
    pub status: Option<String>,
    pub category: Category,
    pub priority: Option<i64>,
    #[serde(rename = "type")]
    pub ticket_type: Option<String>,
    pub assignee: Option<String>,
    pub labels: Vec<String>,
    pub deps: Vec<String>,
    /// Dependencies that are not deleted and not in category `done` or `cancelled` (a
    /// dependency on an unknown ticket waits too).
    pub waiting_on: Vec<String>,
    /// Each dependency's status (`deleted` for a deleted one, `missing` for an unknown one),
    /// for the META-line's `deps=<id>:<status>`. Additive.
    pub dep_status: BTreeMap<String, String>,
    pub links: Vec<String>,
    /// Extra `set` fields by name.
    pub fields: BTreeMap<String, Value>,
    /// Extra set fields by name, each sorted.
    pub sets: BTreeMap<String, Vec<String>>,
    pub deleted: bool,
    pub claim: Option<ClaimDto>,
    /// Unresolved conflicts, every kind, derived `cycle` conflicts included.
    pub open_conflicts: u32,
    /// Unanswered asks that name the ticket.
    pub open_asks: u32,
    /// The ticket's revision (mcp.md 3.9): the HLC of the last change that touched it.
    pub rev: Option<String>,
    pub created: Option<StampDto>,
    pub updated: Option<StampDto>,
}

/// A note (cli.md section 5.2, "Note").
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NoteDto {
    /// The op ID, or `rev:<change ID>` for a revision note.
    pub id: String,
    pub kind: String,
    pub actor: String,
    pub hlc: String,
    pub body: String,
}

/// One candidate of a conflict.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CandidateDto {
    /// `a`, `b`, ... in total order.
    pub label: String,
    pub op: String,
    pub hlc: String,
    pub actor: String,
    /// The replica that wrote the candidate's change, when known.
    pub replica: Option<String>,
    /// Written by this replica.
    pub ours: bool,
    /// The value, for kind `field` only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

/// What resolved a conflict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedByDto {
    pub op: String,
    pub actor: String,
    /// The `resolve` op's choice, or `null` for an implicit resolution.
    pub choice: Option<String>,
}

/// A conflict (cli.md section 5.2, "Conflict"), derived `cycle` conflicts included.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConflictDto {
    pub id: String,
    /// `field`, `desc`, `claim`, `delete`, `create` or `cycle`.
    pub kind: String,
    pub ticket: String,
    pub field: Option<String>,
    /// Kind `cycle`: the cycle's tickets, in order.
    pub members: Option<Vec<String>>,
    pub candidates: Vec<CandidateDto>,
    /// The op that stands; `null` for `desc`, `create` and `cycle`.
    pub result: Option<String>,
    pub resolved: bool,
    pub resolved_by: Option<ResolvedByDto>,
    /// Kind `field`: the field's value on the ticket now. A resolution may have set another
    /// value than `result`'s, and a later write may have changed it. Additive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub now: Option<Value>,
    /// The detail of mcp.md 5.2, filled only when one conflict is read (`get`, `show`).
    /// Additive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Box<ConflictDetail>>,
}

impl ConflictDto {
    /// The human's one-line form (cli.md sections 6.12 and 8): `<cf>  <ticket>  <what>  <body>`,
    /// for a field conflict `3 (ours, laptop) vs 1 (theirs, desk); now 1`, where `now` is the
    /// ticket's value now.
    pub fn human_line(&self) -> String {
        let c = self;
        if c.kind == "cycle" {
            let mut m = c.members.clone().unwrap_or_default();
            if let Some(f) = m.first().cloned() {
                m.push(f);
            }
            return format!("{}  {}  cycle  {}", c.id, c.ticket, m.join(" -> "));
        }
        let machine = |actor: &str| actor.split('/').next().unwrap_or(actor).to_string();
        let side = |cand: &CandidateDto| {
            format!(
                "({}, {})",
                if cand.ours { "ours" } else { "theirs" },
                machine(&cand.actor)
            )
        };
        let value_text = |v: Option<&Value>| match v {
            None | Some(Value::Null) => "null".to_string(),
            Some(Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
        };
        let what = c.field.clone().unwrap_or_else(|| match c.kind.as_str() {
            "desc" => "description".into(),
            k => k.to_string(),
        });
        let body = match c.kind.as_str() {
            "field" => {
                let parts: Vec<String> = c
                    .candidates
                    .iter()
                    .map(|cand| format!("{} {}", value_text(cand.value.as_ref()), side(cand)))
                    .collect();
                // The ticket's value now: a resolution may have set another one than the
                // candidate the fold kept.
                let now = match &c.now {
                    Some(v) => value_text(Some(v)),
                    None => c
                        .result
                        .as_ref()
                        .and_then(|r| c.candidates.iter().find(|x| &x.op == r))
                        .map(|x| value_text(x.value.as_ref()))
                        .unwrap_or_default(),
                };
                format!("{}; now {now}", parts.join(" vs "))
            }
            "desc" => {
                let parts: Vec<String> = c.candidates.iter().map(side).collect();
                format!("overlapping edits {}; now merged", parts.join(" vs "))
            }
            "claim" => {
                let parts: Vec<String> = c
                    .candidates
                    .iter()
                    .map(|cand| format!("{} {}", cand.actor, side(cand)))
                    .collect();
                format!("concurrent claims {}", parts.join(" vs "))
            }
            "delete" => "deleted while edited elsewhere".into(),
            "create" => "two tickets created with one ID; merged".into(),
            _ => String::new(),
        };
        let resolved = match &c.resolved_by {
            Some(r) => format!(
                "  (resolved by {}{})",
                r.actor,
                r.choice
                    .as_ref()
                    .map(|c| format!(", {c}"))
                    .unwrap_or_default()
            ),
            None => String::new(),
        };
        format!("{}  {}  {what}  {body}{resolved}", c.id, c.ticket)
    }
}

/// What `get` of one conflict shows besides its C-line (mcp.md 5.2).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ConflictDetail {
    /// The ticket is deleted now (the result of a `delete` conflict).
    pub deleted: bool,
    /// Kind `desc`: the overlapping hunks of the two versions against their common base, in
    /// order.
    pub hunks: Vec<HunkDto>,
    /// Kind `desc`: the ID of the `revision` note that holds the text that lost the overlapping
    /// hunks (`rev:<change ID>`), if the ticket has it.
    pub revision_note: Option<String>,
    /// Kind `desc`: each candidate's version text (format.md 8.5 `versions[...]`), in label
    /// order, as `[label, text]`.
    pub texts: Vec<(String, String)>,
}

/// One overlapping hunk of a description conflict.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct HunkDto {
    /// The line of the merged description where the hunk starts, counted from 1.
    pub line: usize,
    /// The base's lines, without their line feeds.
    pub base: Vec<String>,
    /// Each candidate's lines, in label order (`a`, then `b`).
    pub sides: Vec<Vec<String>>,
}

/// An answer to an ask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AnswerDto {
    pub text: String,
    pub actor: String,
    pub hlc: String,
    pub op: String,
}

/// An ask (cli.md section 5.2, "Ask").
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AskDto {
    /// The ask's op ID.
    pub id: String,
    /// `q-` and 8 hex characters, then `.<index>` if the op index is not 0.
    pub short: String,
    pub question: String,
    pub options: Vec<String>,
    pub ticket: Option<String>,
    pub actor: String,
    pub hlc: String,
    pub answer: Option<AnswerDto>,
}

/// A ticket with everything (cli.md section 5.2, "TicketFull").
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TicketFull {
    #[serde(flatten)]
    pub ticket: Ticket,
    pub description: String,
    pub desc_head: Option<String>,
    /// In total order, revision notes included.
    pub notes: Vec<NoteDto>,
    /// Resolved ones included.
    pub conflicts: Vec<ConflictDto>,
    /// Asks that name the ticket.
    pub asks: Vec<AskDto>,
}

/// One resolution in a write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedDto {
    pub conflict: String,
    pub choice: String,
    /// The conflict was already resolved, so nothing was written for it.
    pub skipped: bool,
    /// What the resolution did, for output: `priority stays 1`, `priority 1->3`. Additive.
    pub effect: String,
}

/// The result of a command that writes (cli.md section 5.2, "Write").
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WriteDto {
    /// The change ID, or `null` when nothing needed writing.
    pub change: Option<String>,
    pub ticket: Option<String>,
    /// The item forms of the `changed` notice: `status in_progress->review`.
    pub items: Vec<String>,
    pub resolved: Vec<ResolvedDto>,
    /// Conflicts this write itself caused.
    pub new_conflicts: Vec<ConflictDto>,
    /// The ticket's revision after the write.
    pub rev: Option<String>,
    /// Requested values that were already current, so no op was written. Additive.
    pub unchanged: Vec<String>,
}
