//! A small model of what the spec's examples show, used to write the fixtures of
//! `example_project.rs` and the worst cases of the token-budget test compactly. `to_engine.rs`
//! turns it into the engine's typed results, which `matyan_engine::compact` renders.

#![allow(dead_code)]

use serde_json::Value;

pub type ActorId = String;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dep {
    pub id: String,
    pub status: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lease {
    Left(u64),
    Expired,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ticket {
    pub id: String,
    pub status: String,
    pub priority: Option<i64>,
    pub title: String,
    pub held_by: Option<ActorId>,
    pub waiting: Vec<String>,
    pub conflicts: usize,
    pub asks: usize,
    pub stale: bool,
    pub deleted: bool,
    pub ticket_type: Option<String>,
    pub labels: Vec<String>,
    pub deps: Vec<Dep>,
    pub links: Vec<String>,
    pub assignee: Option<String>,
    pub lease: Option<Lease>,
    pub fields: Vec<(String, Value)>,
    pub rev: String,
    pub by: ActorId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub kind: String,
    pub actor: ActorId,
    pub time_ms: u64,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    pub hlc: String,
    pub actor: ActorId,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TicketDetail {
    pub ticket: Ticket,
    pub conflicts: Vec<Conflict>,
    pub asks: Vec<Ask>,
    pub description: String,
    pub desc_head: Option<String>,
    pub notes: Vec<Note>,
    pub created: Option<Stamp>,
    pub claim_since: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictKind {
    Field { field: String },
    Desc,
    Delete { deleted: bool },
    Claim,
    Create,
    Cycle { path: Vec<String> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub ours: bool,
    pub value: Option<Value>,
    pub deletes: bool,
    pub actor: ActorId,
    pub time_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Conflict {
    pub id: String,
    pub ticket: String,
    pub kind: ConflictKind,
    pub candidates: Vec<Candidate>,
    pub standing: Option<usize>,
    pub resolved_by: Option<ActorId>,
}

impl Conflict {
    pub fn is_resolved(&self) -> bool {
        self.resolved_by.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub actor: ActorId,
    pub time_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub id: String,
    pub ticket: Option<String>,
    pub actor: ActorId,
    pub time_ms: u64,
    pub question: String,
    pub options: Vec<String>,
    pub answer: Option<Answer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DescChange {
    Replaced,
    Edits(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ChangeItem {
    Field {
        name: String,
        old: Option<Value>,
        new: Option<Value>,
    },
    Title,
    Description(DescChange),
    Set {
        name: String,
        added: Vec<String>,
        removed: Vec<String>,
    },
    Note {
        kind: String,
        body: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NextOut {
    pub you_hold: Vec<String>,
    pub ready: usize,
    pub tickets: Vec<Ticket>,
    pub claimed: Option<NextClaimed>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NextClaimed {
    pub claim: ClaimOut,
    pub more_ready: usize,
    pub detail: TicketDetail,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchOut {
    pub query: Option<String>,
    pub total: usize,
    pub offset: usize,
    pub tickets: Vec<Ticket>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimKind {
    Claimed,
    Renewed,
    TookOver { from: ActorId },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClaimOut {
    pub ticket: String,
    pub kind: ClaimKind,
    pub status: Option<(String, String)>,
    pub lease_s: u64,
    pub local_until_sync: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusOutcome {
    Changed { old: String, new: String },
    Stays(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseOut {
    pub ticket: String,
    pub status: StatusOutcome,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateOut {
    pub ticket: Ticket,
    pub claimed_lease_s: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    pub conflict: String,
    pub choice: String,
    pub effect: String,
    pub skipped: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UpdateOut {
    pub ticket: String,
    pub items: Vec<ChangeItem>,
    pub unchanged: Vec<String>,
    pub resolutions: Vec<Resolution>,
    pub new_conflicts: Vec<Conflict>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandoffRelease {
    Released(StatusOutcome),
    NotHolder { holder: Option<ActorId> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffOut {
    pub ticket: String,
    pub release: Option<HandoffRelease>,
    pub status: Option<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimState {
    Held { left_s: u64, by: ActorId },
    Expired { ago_s: u64 },
    Released { at_ms: u64 },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResumeTicket {
    pub detail: TicketDetail,
    pub claim: ClaimState,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResumeOut {
    pub project: String,
    pub prefix: String,
    pub trusted: bool,
    pub held: Vec<ResumeTicket>,
    pub asks: Vec<Ask>,
    pub conflicts: Vec<Conflict>,
    pub context: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskOut {
    pub id: String,
    pub ticket: Option<String>,
    pub status: Option<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LostHow {
    EarlierClaim,
    TookOver,
    Released,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    ClaimLost {
        ticket: String,
        by: ActorId,
        how: LostHow,
    },
    Conflict(Conflict),
    Changed {
        ticket: String,
        by: ActorId,
        items: Vec<ChangeItem>,
    },
    Answered {
        ask: String,
        ticket: Option<String>,
        by: ActorId,
        answer: String,
    },
    /// An engine warning or a state notice, as a whole line.
    Line {
        kind: String,
        line: String,
    },
}

/// An error as the engine reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct ErrorOut {
    pub code: &'static str,
    pub message: String,
    pub hint: Option<String>,
    pub current: Option<TicketDetail>,
}
