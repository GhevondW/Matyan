//! The parameters of the 12 tools (mcp.md section 5), as they arrive in `tools/call`.
//!
//! Every struct refuses unknown keys (`additionalProperties: false`). Shape errors (a wrong type,
//! an unknown or missing key) are protocol faults and become JSON-RPC errors; range and
//! consistency rules are checked by [`validate`] and become `E_ARG` tool errors (mcp.md
//! section 1 and section 6). The schema descriptions are kept short on purpose: the tool
//! definitions cost context in every session (mcp.md section 9).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use matyan_engine::Error;

// `detail`: compact (the default) or everything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Detail {
    #[default]
    Compact,
    Full,
}

impl Detail {
    pub fn is_full(self) -> bool {
        self == Detail::Full
    }
}

// `search.held`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Held {
    // Claimed right now by this session.
    Me,
    // By any session of this agent.
    Agent,
    // By anyone.
    Any,
    // By nobody.
    None,
}

// `search.category`: a status category (format.md section 9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Todo,
    Active,
    Blocked,
    Review,
    Done,
    Cancelled,
}

impl Category {
    pub fn to_core(self) -> matyan_core::query::Category {
        use matyan_core::query::Category as C;
        match self {
            Category::Todo => C::Todo,
            Category::Active => C::Active,
            Category::Blocked => C::Blocked,
            Category::Review => C::Review,
            Category::Done => C::Done,
            Category::Cancelled => C::Cancelled,
        }
    }
}

// `search.has`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Has {
    // Unresolved conflicts.
    Conflict,
    // Open asks.
    Ask,
}

// `update.choice` (mcp.md section 3.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    Keep,
    Ours,
    Theirs,
    Edit,
    Dismiss,
}

impl Choice {
    pub fn as_str(self) -> &'static str {
        match self {
            Choice::Keep => "keep",
            Choice::Ours => "ours",
            Choice::Theirs => "theirs",
            Choice::Edit => "edit",
            Choice::Dismiss => "dismiss",
        }
    }
}

// One `update.description_edits` entry: an exact replacement.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DescEdit {
    pub old: String,
    pub new: String,
}

/// `next` (mcp.md section 5.1).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NextParams {
    /// Claim the first ready ticket and return it
    pub claim: Option<bool>,
    /// Default 3; ignored with claim
    #[schemars(range(min = 1, max = 20))]
    pub limit: Option<i64>,
    /// Only tickets with all these labels
    pub labels: Option<Vec<String>>,
    /// Only tickets of this type
    #[serde(rename = "type")]
    pub ticket_type: Option<String>,
    /// Lease in seconds for claim
    #[schemars(range(min = 60, max = 86400))]
    pub lease_s: Option<i64>,
    /// With claim: set a todo ticket in progress (default true)
    pub start: Option<bool>,
    pub detail: Option<Detail>,
}

impl NextParams {
    pub fn claim(&self) -> bool {
        self.claim.unwrap_or(false)
    }
    pub fn limit(&self) -> usize {
        self.limit.unwrap_or(3) as usize
    }
    pub fn start(&self) -> bool {
        self.start.unwrap_or(true)
    }
    pub fn detail(&self) -> Detail {
        self.detail.unwrap_or_default()
    }
}

/// `get` (mcp.md section 5.2).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetParams {
    /// Ticket ID or alias, cf-... conflict, or q-... ask
    pub id: String,
    pub detail: Option<Detail>,
}

impl GetParams {
    pub fn detail(&self) -> Detail {
        self.detail.unwrap_or_default()
    }
}

/// `search` (mcp.md section 5.3).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchParams {
    /// Words in titles, descriptions, notes; "a phrase", prefix*
    pub query: Option<String>,
    /// Only these statuses
    pub status: Option<Vec<String>>,
    /// Default: todo, active, blocked, review
    pub category: Option<Vec<Category>>,
    /// Only tickets with all these labels
    pub labels: Option<Vec<String>>,
    #[serde(rename = "type")]
    pub ticket_type: Option<String>,
    /// Claimed right now by me, my agent, anyone, nobody
    pub held: Option<Held>,
    pub has: Option<Vec<Has>>,
    pub include_deleted: Option<bool>,
    /// Default 20
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<i64>,
    #[schemars(range(min = 0))]
    pub offset: Option<i64>,
    pub detail: Option<Detail>,
}

impl SearchParams {
    pub fn limit(&self) -> usize {
        self.limit.unwrap_or(20) as usize
    }
    pub fn offset(&self) -> usize {
        self.offset.unwrap_or(0) as usize
    }
    pub fn include_deleted(&self) -> bool {
        self.include_deleted.unwrap_or(false)
    }
    pub fn detail(&self) -> Detail {
        self.detail.unwrap_or_default()
    }
    /// The categories to search: the given ones, or the default open categories when neither
    /// `status` nor `category` is given.
    pub fn categories(&self) -> Vec<matyan_core::query::Category> {
        use matyan_core::query::Category as C;
        match (&self.category, &self.status) {
            (Some(list), _) => list.iter().map(|c| c.to_core()).collect(),
            (None, Some(_)) => Vec::new(),
            (None, None) => vec![C::Todo, C::Active, C::Blocked, C::Review],
        }
    }
}

/// `claim` (mcp.md section 5.4).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClaimParams {
    /// Ticket ID or alias
    pub id: String,
    #[schemars(range(min = 60, max = 86400))]
    pub lease_s: Option<i64>,
    /// Take it from another session of this agent
    pub takeover: Option<bool>,
    /// Set a todo ticket in progress (default true)
    pub start: Option<bool>,
    /// Fail if the ticket changed since this rev
    pub if_rev: Option<String>,
    /// Fail unless the ticket has this status
    pub if_status: Option<String>,
}

impl ClaimParams {
    pub fn takeover(&self) -> bool {
        self.takeover.unwrap_or(false)
    }
    pub fn start(&self) -> bool {
        self.start.unwrap_or(true)
    }
}

/// `release` (mcp.md section 5.5).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReleaseParams {
    pub id: String,
    /// Status to set (default: in progress goes back to todo)
    pub status: Option<String>,
    /// Release another session of this agent's claim
    pub force: Option<bool>,
    pub if_rev: Option<String>,
    pub if_status: Option<String>,
}

impl ReleaseParams {
    pub fn force(&self) -> bool {
        self.force.unwrap_or(false)
    }
}

/// `create` (mcp.md section 5.6).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateParams {
    /// 1-200 chars, one line
    pub title: String,
    /// Markdown
    pub description: Option<String>,
    /// Default task
    #[serde(rename = "type")]
    pub ticket_type: Option<String>,
    /// 0 is most urgent; default 2
    #[schemars(range(min = 0, max = 4))]
    pub priority: Option<i64>,
    pub status: Option<String>,
    pub labels: Option<Vec<String>>,
    /// Tickets this one waits for
    pub deps: Option<Vec<String>>,
    /// Tickets that wait for this one
    pub blocks: Option<Vec<String>>,
    /// kind:target, e.g. related:mt-2b8xq
    pub links: Option<Vec<String>>,
    /// The ticket where you found this work
    pub discovered_from: Option<String>,
    pub assignee: Option<String>,
    /// Also claim it
    pub claim: Option<bool>,
}

impl CreateParams {
    pub fn claim(&self) -> bool {
        self.claim.unwrap_or(false)
    }
}

/// `update` (mcp.md section 5.7).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateParams {
    pub id: String,
    pub title: Option<String>,
    pub status: Option<String>,
    #[schemars(range(min = 0, max = 4))]
    pub priority: Option<i64>,
    /// null clears it
    #[serde(default, deserialize_with = "present")]
    pub assignee: Option<Option<String>>,
    #[serde(rename = "type")]
    pub ticket_type: Option<String>,
    /// true deletes, false restores
    pub deleted: Option<bool>,
    /// +label or -label
    pub labels: Option<Vec<String>>,
    /// +id or -id
    pub deps: Option<Vec<String>>,
    /// +kind:target or -kind:target
    pub links: Option<Vec<String>>,
    /// Extra fields: name to JSON value; null clears
    pub fields: Option<BTreeMap<String, Value>>,
    /// The whole new text
    pub description: Option<String>,
    /// Text to add at the end
    pub description_append: Option<String>,
    /// Exact replacements; each old must occur once
    pub description_edits: Option<Vec<DescEdit>>,
    /// Conflict IDs to resolve
    pub resolve: Option<Vec<String>>,
    pub choice: Option<Choice>,
    /// Candidate label (a, b, ...) instead of ours/theirs
    pub pick: Option<String>,
    pub if_rev: Option<String>,
    pub if_status: Option<String>,
}

impl UpdateParams {
    /// Whether the call changes anything besides resolving conflicts.
    pub fn changes_anything(&self) -> bool {
        self.title.is_some()
            || self.status.is_some()
            || self.priority.is_some()
            || self.assignee.is_some()
            || self.ticket_type.is_some()
            || self.deleted.is_some()
            || self.labels.as_ref().is_some_and(|v| !v.is_empty())
            || self.deps.as_ref().is_some_and(|v| !v.is_empty())
            || self.links.as_ref().is_some_and(|v| !v.is_empty())
            || self.fields.as_ref().is_some_and(|v| !v.is_empty())
            || self.description.is_some()
            || self.description_append.is_some()
            || self
                .description_edits
                .as_ref()
                .is_some_and(|v| !v.is_empty())
    }

    /// The effective choice for `resolve` (mcp.md section 3.7): the given one, else `edit` when
    /// the call changes anything else and `keep` otherwise. A `pick` without a choice counts as
    /// the pick.
    pub fn choice(&self) -> Choice {
        self.choice.unwrap_or(if self.changes_anything() {
            Choice::Edit
        } else {
            Choice::Keep
        })
    }
}

/// `comment` (mcp.md section 5.8).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CommentParams {
    pub id: String,
    /// Markdown
    pub body: String,
    /// comment (default), worklog or another note kind
    pub kind: Option<String>,
}

impl CommentParams {
    pub fn kind(&self) -> &str {
        self.kind.as_deref().unwrap_or("comment")
    }
}

/// `handoff` (mcp.md section 5.9).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HandoffParams {
    pub id: String,
    /// Done:, Next:, Files:, Open: lines
    pub body: String,
    /// Also release the claim
    pub release: Option<bool>,
    /// Status to set
    pub status: Option<String>,
    pub if_rev: Option<String>,
    pub if_status: Option<String>,
}

impl HandoffParams {
    pub fn release(&self) -> bool {
        self.release.unwrap_or(false)
    }
}

/// `resume` (mcp.md section 5.10).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResumeParams {
    /// The model you run on, e.g. claude-opus-5-5
    pub model: Option<String>,
    /// Default 10
    #[schemars(range(min = 1, max = 50))]
    pub limit: Option<i64>,
    /// Include the project context (default true)
    pub context: Option<bool>,
    /// full shows each ticket as a G-block
    pub detail: Option<Detail>,
}

impl ResumeParams {
    pub fn limit(&self) -> usize {
        self.limit.unwrap_or(10) as usize
    }
    pub fn context(&self) -> bool {
        self.context.unwrap_or(true)
    }
    pub fn detail(&self) -> Detail {
        self.detail.unwrap_or_default()
    }
}

/// `ask_human` (mcp.md section 5.11).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskParams {
    /// What you need decided and why
    pub question: String,
    /// Up to 10 answers to choose from
    pub options: Option<Vec<String>>,
    /// The ticket it is about
    pub ticket: Option<String>,
    /// Also set the ticket blocked
    pub block: Option<bool>,
}

impl AskParams {
    pub fn block(&self) -> bool {
        self.block.unwrap_or(false)
    }
}

/// `sync` (mcp.md section 5.12).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SyncParams {
    /// false: commit, fetch and merge, but don't push
    pub push: Option<bool>,
}

impl SyncParams {
    pub fn push(&self) -> bool {
        self.push.unwrap_or(true)
    }
}

/// A key that is present, even as `null`, is `Some`; an absent key is `None` (through
/// `default`). Used where `null` means "clear".
fn present<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

// ------------------------------------------------------------------ validation

fn arg(message: impl Into<String>) -> Error {
    Error::arg(message)
}

fn range(name: &str, value: Option<i64>, min: i64, max: i64) -> Result<(), Error> {
    match value {
        Some(v) if v < min || v > max => {
            Err(arg(format!("{name} must be from {min} to {max}, not {v}")))
        }
        _ => Ok(()),
    }
}

fn not_empty(name: &str, value: &str) -> Result<(), Error> {
    if value.trim().is_empty() {
        Err(arg(format!("{name} must not be empty")))
    } else {
        Ok(())
    }
}

fn opt_not_empty(name: &str, value: Option<&str>) -> Result<(), Error> {
    value.map_or(Ok(()), |v| not_empty(name, v))
}

fn max_bytes(name: &str, value: &str, max: usize) -> Result<(), Error> {
    if value.len() > max {
        Err(arg(format!(
            "{name} is {} bytes; at most {max} are allowed",
            value.len()
        )))
    } else {
        Ok(())
    }
}

/// A body of 1 to 65,536 bytes.
fn body(name: &str, value: &str) -> Result<(), Error> {
    not_empty(name, value)?;
    max_bytes(name, value, 65_536)
}

fn title(value: &str) -> Result<(), Error> {
    let n = value.chars().count();
    if value.trim().is_empty() || n > 200 {
        return Err(arg(format!("title must be 1 to 200 characters, not {n}")));
    }
    if value.contains(['\n', '\r']) {
        return Err(arg("title must be one line"));
    }
    Ok(())
}

/// Elements of an `update` set parameter: `+<value>` or `-<value>`.
fn signed(name: &str, values: Option<&Vec<String>>) -> Result<(), Error> {
    for v in values.into_iter().flatten() {
        let ok = v.len() > 1 && (v.starts_with('+') || v.starts_with('-'));
        if !ok {
            return Err(arg(format!(
                "each element of {name} is +<value> or -<value>, not {v:?}"
            )));
        }
    }
    Ok(())
}

/// The checks of mcp.md section 5 that need no project data. The backend checks the rest
/// (IDs, statuses, guards) and also returns `E_ARG` where they are malformed.
pub mod validate {
    use super::*;

    pub fn next(p: &NextParams) -> Result<(), Error> {
        range("limit", p.limit, 1, 20)?;
        range("lease_s", p.lease_s, 60, 86_400)
    }

    pub fn get(p: &GetParams) -> Result<(), Error> {
        not_empty("id", &p.id)
    }

    pub fn search(p: &SearchParams) -> Result<(), Error> {
        range("limit", p.limit, 1, 100)?;
        range("offset", p.offset, 0, i64::MAX)
    }

    pub fn claim(p: &ClaimParams) -> Result<(), Error> {
        not_empty("id", &p.id)?;
        range("lease_s", p.lease_s, 60, 86_400)?;
        opt_not_empty("if_rev", p.if_rev.as_deref())?;
        opt_not_empty("if_status", p.if_status.as_deref())
    }

    pub fn release(p: &ReleaseParams) -> Result<(), Error> {
        not_empty("id", &p.id)?;
        opt_not_empty("status", p.status.as_deref())?;
        opt_not_empty("if_rev", p.if_rev.as_deref())?;
        opt_not_empty("if_status", p.if_status.as_deref())
    }

    pub fn create(p: &CreateParams) -> Result<(), Error> {
        title(&p.title)?;
        if let Some(d) = &p.description {
            max_bytes("description", d, 65_536)?;
        }
        range("priority", p.priority, 0, 4)?;
        opt_not_empty("type", p.ticket_type.as_deref())?;
        opt_not_empty("status", p.status.as_deref())?;
        opt_not_empty("discovered_from", p.discovered_from.as_deref())
    }

    pub fn update(p: &UpdateParams) -> Result<(), Error> {
        not_empty("id", &p.id)?;
        if let Some(t) = &p.title {
            title(t)?;
        }
        range("priority", p.priority, 0, 4)?;
        opt_not_empty("status", p.status.as_deref())?;
        opt_not_empty("type", p.ticket_type.as_deref())?;
        signed("labels", p.labels.as_ref())?;
        signed("deps", p.deps.as_ref())?;
        signed("links", p.links.as_ref())?;
        let descs = [
            p.description.is_some(),
            p.description_append.is_some(),
            p.description_edits.is_some(),
        ];
        if descs.iter().filter(|b| **b).count() > 1 {
            return Err(arg(
                "give at most one of description, description_append and description_edits",
            ));
        }
        for d in [&p.description, &p.description_append]
            .into_iter()
            .flatten()
        {
            max_bytes("description", d, 65_536)?;
        }
        if let Some(edits) = &p.description_edits {
            if edits.is_empty() {
                return Err(arg("description_edits must not be empty"));
            }
            if let Some(i) = edits.iter().position(|e| e.old.is_empty()) {
                return Err(arg(format!("description_edits[{i}].old must not be empty")));
            }
        }
        let resolving = p.resolve.as_ref().is_some_and(|r| !r.is_empty());
        if p.resolve.as_ref().is_some_and(|r| r.is_empty()) {
            return Err(arg("resolve must not be empty"));
        }
        if !resolving && (p.choice.is_some() || p.pick.is_some()) {
            return Err(arg("choice and pick need resolve"));
        }
        if let Some(pick) = &p.pick {
            // Labels go a, b, ..., z, aa, ab, ... (format.md section 6).
            let ok = !pick.is_empty() && pick.bytes().all(|b| b.is_ascii_lowercase());
            if !ok {
                return Err(arg(format!(
                    "pick is a candidate label such as \"a\", not {pick:?}"
                )));
            }
            if matches!(p.choice, Some(c) if !matches!(c, Choice::Ours | Choice::Theirs)) {
                return Err(arg(
                    "pick replaces ours or theirs; it can't go with another choice",
                ));
            }
        }
        if !p.changes_anything() && !resolving {
            return Err(arg("nothing to change: give a field to change or resolve"));
        }
        opt_not_empty("if_rev", p.if_rev.as_deref())?;
        opt_not_empty("if_status", p.if_status.as_deref())
    }

    pub fn comment(p: &CommentParams) -> Result<(), Error> {
        not_empty("id", &p.id)?;
        body("body", &p.body)?;
        let kind = p.kind();
        match kind {
            "handoff" => Err(arg(
                "kind handoff is written by the handoff tool; call handoff",
            )),
            "revision" => Err(arg("kind revision is reserved")),
            k if !matyan_core::ids::is_name(k) => Err(arg(format!(
                "kind must match [a-z][a-z0-9_]{{0,31}}, not {k:?}"
            ))),
            _ => Ok(()),
        }
    }

    pub fn handoff(p: &HandoffParams) -> Result<(), Error> {
        not_empty("id", &p.id)?;
        body("body", &p.body)?;
        opt_not_empty("status", p.status.as_deref())?;
        opt_not_empty("if_rev", p.if_rev.as_deref())?;
        opt_not_empty("if_status", p.if_status.as_deref())
    }

    pub fn resume(p: &ResumeParams) -> Result<(), Error> {
        range("limit", p.limit, 1, 50)?;
        opt_not_empty("model", p.model.as_deref())
    }

    pub fn ask_human(p: &AskParams) -> Result<(), Error> {
        not_empty("question", &p.question)?;
        max_bytes("question", &p.question, 4096)?;
        if let Some(options) = &p.options {
            if options.len() > 10 {
                return Err(arg(format!(
                    "at most 10 options are allowed, not {}",
                    options.len()
                )));
            }
            for (i, o) in options.iter().enumerate() {
                let n = o.chars().count();
                if o.trim().is_empty() || n > 200 {
                    return Err(arg(format!(
                        "options[{i}] must be 1 to 200 characters, not {n}"
                    )));
                }
            }
        }
        opt_not_empty("ticket", p.ticket.as_deref())?;
        if p.block() && p.ticket.is_none() {
            return Err(arg("block needs ticket"));
        }
        Ok(())
    }

    pub fn sync(_: &SyncParams) -> Result<(), Error> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matyan_engine::ErrorCode;
    use serde_json::json;

    fn parse<T: for<'de> Deserialize<'de>>(v: Value) -> Result<T, serde_json::Error> {
        serde_json::from_value(v)
    }

    #[test]
    fn unknown_keys_are_refused() {
        assert!(parse::<NextParams>(json!({"limt": 3})).is_err());
        assert!(parse::<GetParams>(json!({})).is_err());
        assert!(parse::<NextParams>(json!({})).is_ok());
    }

    #[test]
    fn assignee_null_is_not_absent() {
        let p: UpdateParams = parse(json!({"id": "mt-1234", "assignee": null})).unwrap();
        assert_eq!(p.assignee, Some(None));
        let p: UpdateParams = parse(json!({"id": "mt-1234"})).unwrap();
        assert_eq!(p.assignee, None);
        let p: UpdateParams = parse(json!({"id": "mt-1234", "assignee": "bob"})).unwrap();
        assert_eq!(p.assignee, Some(Some("bob".into())));
    }

    #[test]
    fn ranges_and_contradictions_are_e_arg() {
        let p: NextParams = parse(json!({"limit": 0})).unwrap();
        assert_eq!(validate::next(&p).unwrap_err().code, ErrorCode::Arg);
        let p: UpdateParams =
            parse(json!({"id": "mt-1234", "description": "a", "description_append": "b"})).unwrap();
        assert_eq!(validate::update(&p).unwrap_err().code, ErrorCode::Arg);
        let p: UpdateParams = parse(json!({"id": "mt-1234"})).unwrap();
        assert_eq!(validate::update(&p).unwrap_err().code, ErrorCode::Arg);
        let p: UpdateParams = parse(json!({"id": "mt-1234", "labels": ["m1"]})).unwrap();
        assert_eq!(validate::update(&p).unwrap_err().code, ErrorCode::Arg);
        let p: UpdateParams =
            parse(json!({"id": "mt-1234", "resolve": ["cf-0123456789ab"]})).unwrap();
        assert!(validate::update(&p).is_ok());
        assert_eq!(p.choice(), Choice::Keep);
        let p: CommentParams =
            parse(json!({"id": "mt-1234", "body": "x", "kind": "handoff"})).unwrap();
        assert_eq!(validate::comment(&p).unwrap_err().code, ErrorCode::Arg);
        let p: AskParams = parse(json!({"question": "q?", "block": true})).unwrap();
        assert_eq!(validate::ask_human(&p).unwrap_err().code, ErrorCode::Arg);
        let p: CreateParams = parse(json!({"title": "two\nlines"})).unwrap();
        assert_eq!(validate::create(&p).unwrap_err().code, ErrorCode::Arg);
    }

    #[test]
    fn pick_takes_every_candidate_label() {
        let pick = |label: &str| {
            let p: UpdateParams =
                parse(json!({"id": "mt-1234", "resolve": ["cf-0123456789ab"], "pick": label}))
                    .unwrap();
            validate::update(&p)
        };
        assert!(pick("a").is_ok());
        // The 27th candidate and later (format.md section 6).
        assert!(pick("aa").is_ok());
        for bad in ["", "A", "a1", "b c"] {
            assert_eq!(pick(bad).unwrap_err().code, ErrorCode::Arg, "{bad:?}");
        }
    }

    #[test]
    fn choice_defaults() {
        let p: UpdateParams =
            parse(json!({"id": "mt-1234", "priority": 1, "resolve": ["cf-0123456789ab"]})).unwrap();
        assert_eq!(p.choice(), Choice::Edit);
    }
}
