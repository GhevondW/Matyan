//! The compact text of mcp.md section 4: T-lines, META-lines, C-lines, Q-lines, notes and
//! G-blocks, and the response bodies of the twelve tools. The MCP server and the CLI's
//! `--compact` format share this module, so the CLI prints byte for byte what the MCP tool
//! returns (cli.md section 7).
//!
//! Everything here is a pure function of the engine's typed results and a [`View`] (who is
//! asking, and when).

use matyan_store::fsutil::format_utc;

use crate::dto::{AskDto, ConflictDto, NoteDto, Ticket, TicketFull, WriteDto};
use crate::error::Error;
use crate::notices::Notice;
use crate::ops::{
    AskResult, ClaimKind, ClaimResult, CreateResult, HandoffResult, NextClaimResult, ReleaseResult,
    StatusChange, UpdateResult, format_dur,
};
use crate::read::{NextResult, ResumeResult, SearchResult};

/// Who reads the output, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    /// This session's actor ID (`me`).
    pub me: String,
    /// Now, in milliseconds.
    pub now_ms: u64,
    /// Show everything (`detail: "full"`).
    pub full: bool,
}

impl View {
    pub fn new(me: impl Into<String>, now_ms: u64) -> Self {
        View {
            me: me.into(),
            now_ms,
            full: false,
        }
    }

    pub fn full(mut self, full: bool) -> Self {
        self.full = full;
        self
    }

    /// An actor as output writes it: `me`, `#<session>` for another session of this agent, or
    /// the actor ID (in double quotes if it has a space).
    pub fn actor(&self, id: &str) -> String {
        if id == self.me {
            return "me".into();
        }
        if let Some((prefix, session)) = id.split_once('#')
            && crate::actor::agent_prefix(&self.me) == prefix
        {
            return format!("#{session}");
        }
        if id.contains(' ') {
            format!("\"{id}\"")
        } else {
            id.to_string()
        }
    }

    /// `MM-DDTHH:MMZ` (with `YYYY-` when the year is not the current one) for an HLC text.
    pub fn time(&self, hlc: &str) -> String {
        let t: Option<matyan_core::Hlc> = hlc.parse().ok();
        match t {
            Some(h) => self.time_ms(h.wall_ms),
            None => hlc.to_string(),
        }
    }

    /// [`View::time`] for milliseconds.
    pub fn time_ms(&self, ms: u64) -> String {
        let s = format_utc(ms);
        let now = format_utc(self.now_ms);
        if s[..4] == now[..4] {
            format!("{}Z", &s[5..16])
        } else {
            format!("{}Z", &s[..16])
        }
    }
}

fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut c: String = s.chars().take(n).collect();
        c.push_str("...");
        c
    }
}

fn json(v: &serde_json::Value) -> String {
    matyan_core::canonical::to_canonical(v)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .unwrap_or_else(|| v.to_string())
}

/// The T-line.
pub fn t_line(v: &View, t: &Ticket) -> String {
    t_line_with(v, t, false)
}

/// The T-line of a stale ticket in `next` (active, no valid claim): the flag `stale` before
/// `deleted` (mcp.md 4.3).
pub fn t_line_stale(v: &View, t: &Ticket) -> String {
    t_line_with(v, t, true)
}

fn t_line_with(v: &View, t: &Ticket, stale: bool) -> String {
    let mut flags = Vec::new();
    if let Some(c) = &t.claim
        && c.active
    {
        flags.push(format!("held:{}", v.actor(&c.actor)));
    }
    if !t.waiting_on.is_empty() {
        flags.push(format!("wait:{}", t.waiting_on.join(",")));
    }
    if t.open_conflicts > 0 {
        flags.push(format!("cf:{}", t.open_conflicts));
    }
    if t.open_asks > 0 {
        flags.push(format!("ask:{}", t.open_asks));
    }
    if stale {
        flags.push("stale".into());
    }
    if t.deleted {
        flags.push("deleted".into());
    }
    let prio = t.priority.map_or("p-".to_string(), |p| format!("p{p}"));
    let flags = if flags.is_empty() {
        if t.title.starts_with('[') {
            " []".to_string()
        } else {
            String::new()
        }
    } else {
        format!(" [{}]", flags.join(" "))
    };
    format!(
        "{} {} {prio}{flags} {}",
        t.id,
        t.status.as_deref().unwrap_or("-"),
        t.title
    )
}

/// The META-line.
pub fn meta_line(v: &View, t: &Ticket) -> String {
    let full = v.full;
    let mut parts: Vec<String> = Vec::new();
    let mut put = |k: &str, val: String| {
        if !val.is_empty() {
            parts.push(format!("{k}={val}"));
        } else if full {
            parts.push(format!("{k}=-"));
        }
    };
    put("type", t.ticket_type.clone().unwrap_or_default());
    put("labels", t.labels.join(","));
    put(
        "deps",
        t.deps
            .iter()
            .map(|d| {
                format!(
                    "{d}:{}",
                    t.dep_status.get(d).map(String::as_str).unwrap_or("missing")
                )
            })
            .collect::<Vec<_>>()
            .join(","),
    );
    put("links", t.links.join(","));
    put(
        "assignee",
        t.assignee
            .as_ref()
            .map(|a| {
                if a.contains(' ') {
                    json(&serde_json::Value::String(a.clone()))
                } else {
                    a.clone()
                }
            })
            .unwrap_or_default(),
    );
    put(
        "lease",
        match &t.claim {
            Some(c) if c.active => format_dur(c.expires_ms.saturating_sub(v.now_ms)),
            Some(_) => "expired".into(),
            None => String::new(),
        },
    );
    put(
        "fields",
        t.fields
            .iter()
            .filter(|(k, _)| k.as_str() != "import")
            .map(|(k, val)| format!("{k}:{}", json(val)))
            .collect::<Vec<_>>()
            .join(","),
    );
    parts.push(format!("rev={}", t.rev.as_deref().unwrap_or("-")));
    parts.push(format!(
        "by={}",
        t.updated
            .as_ref()
            .map(|u| v.actor(&u.actor))
            .unwrap_or_else(|| "-".into())
    ));
    parts.join(" ")
}

/// The C-line. `deleted` is whether the conflict's ticket is deleted now (for `delete`).
pub fn c_line(v: &View, c: &ConflictDto, deleted: bool) -> String {
    if c.kind == "cycle" {
        let members = c.members.clone().unwrap_or_default();
        let mut path = members.clone();
        if let Some(first) = members.first() {
            path.push(first.clone());
        }
        return format!("{} cycle: {}", c.id, path.join(" -> "));
    }
    let field = c
        .field
        .as_ref()
        .map(|f| format!(" {f}"))
        .unwrap_or_default();
    let max = if v.full { usize::MAX } else { 3 };
    let mut cands: Vec<String> = c
        .candidates
        .iter()
        .take(max)
        .map(|cand| {
            let value = match c.kind.as_str() {
                "field" => {
                    let j = json(cand.value.as_ref().unwrap_or(&serde_json::Value::Null));
                    if v.full { j } else { cut(&j, 60) }
                }
                "desc" => "text".into(),
                "delete" => {
                    if c.result.as_deref() == Some(cand.op.as_str()) {
                        "delete".into()
                    } else {
                        "edit".into()
                    }
                }
                "claim" => "claim".into(),
                other => other.to_string(),
            };
            format!(
                "{}{} {value} by {} {}",
                cand.label,
                if cand.ours { "*" } else { "" },
                v.actor(&cand.actor),
                v.time(&cand.hlc)
            )
        })
        .collect();
    if c.candidates.len() > max {
        cands.push(format!("+{} more", c.candidates.len() - max));
    }
    let result = match c.kind.as_str() {
        "field" | "claim" => c
            .result
            .as_ref()
            .and_then(|r| c.candidates.iter().find(|cand| &cand.op == r))
            .map(|cand| cand.label.clone())
            .unwrap_or_else(|| "-".into()),
        "desc" => "merge".into(),
        "delete" => {
            if deleted {
                "deleted".into()
            } else {
                "restored".into()
            }
        }
        _ => "merged".into(),
    };
    let resolved = c
        .resolved_by
        .as_ref()
        .map(|r| format!(" (resolved by {})", v.actor(&r.actor)))
        .unwrap_or_default();
    format!(
        "{} {} {}{field}: {} => {result}{resolved}",
        c.id,
        c.kind,
        c.ticket,
        cands.join(" | ")
    )
}

/// The Q-line, with the answer on a second line if there is one.
pub fn q_line(v: &View, a: &AskDto) -> String {
    let n = if v.full { usize::MAX } else { 300 };
    let state = if a.answer.is_some() {
        "answered"
    } else {
        "open"
    };
    let ticket = a
        .ticket
        .as_ref()
        .map(|t| format!(" {t}"))
        .unwrap_or_default();
    let options = if a.options.is_empty() {
        String::new()
    } else {
        format!(
            " options: {}",
            a.options
                .iter()
                .enumerate()
                .map(|(i, o)| format!("{}) {o}", i + 1))
                .collect::<Vec<_>>()
                .join("; ")
        )
    };
    let mut s = format!(
        "{} {state}{ticket} by {} {}: {}{options}",
        a.short,
        v.actor(&a.actor),
        v.time(&a.hlc),
        cut(&a.question, n)
    );
    if let Some(ans) = &a.answer {
        s.push_str(&format!(
            "\n  answer by {} {}: {}",
            v.actor(&ans.actor),
            v.time(&ans.hlc),
            cut(&ans.text, n)
        ));
    }
    s
}

/// A note: header line and body.
pub fn note(v: &View, n: &NoteDto, max: usize) -> String {
    let body = if n.body.chars().count() > max {
        cut(&n.body, max)
    } else {
        n.body.clone()
    };
    format!(
        "--- {} by {} {}\n{}",
        n.kind,
        v.actor(&n.actor),
        v.time(&n.hlc),
        body.trim_end_matches('\n')
    )
}

/// The G-block of one ticket.
pub fn g_block(v: &View, t: &TicketFull) -> String {
    let mut out = vec![t_line(v, &t.ticket), meta_line(v, &t.ticket)];
    if v.full {
        if let Some(c) = &t.ticket.created {
            out.push(format!("created {} by {}", c.hlc, v.actor(&c.actor)));
        }
        if let Some(c) = &t.ticket.claim {
            out.push(format!("claim since {} by {}", c.since, v.actor(&c.actor)));
        }
    }
    let conflicts: Vec<&ConflictDto> = t
        .conflicts
        .iter()
        .filter(|c| v.full || !c.resolved)
        .collect();
    let max_c = if v.full { usize::MAX } else { 5 };
    for c in conflicts.iter().take(max_c) {
        out.push(c_line(v, c, t.ticket.deleted));
    }
    if conflicts.len() > max_c {
        out.push(format!("+{} more", conflicts.len() - max_c));
    }
    let asks: Vec<&AskDto> = t
        .asks
        .iter()
        .filter(|a| v.full || a.answer.is_none())
        .collect();
    let max_q = if v.full { usize::MAX } else { 3 };
    for a in asks.iter().take(max_q) {
        out.push(q_line(v, a));
    }
    if asks.len() > max_q {
        out.push(format!("+{} more", asks.len() - max_q));
    }
    if !t.description.is_empty() {
        out.push("--- description".into());
        let text = t.description.trim_end_matches('\n');
        if v.full || text.chars().count() <= 2000 {
            out.push(text.to_string());
        } else {
            let head: String = text.chars().take(2000).collect();
            let cut_at = head.rfind('\n').unwrap_or(head.len());
            let shown = &head[..cut_at];
            let rest = text.chars().count() - shown.chars().count();
            out.push(format!("{shown}\n... (+{rest} chars; detail:\"full\")"));
        }
    }
    if v.full {
        for n in &t.notes {
            out.push(note(v, n, usize::MAX));
        }
    } else {
        let visible: Vec<&NoteDto> = t.notes.iter().filter(|n| n.kind != "revision").collect();
        let handoff = visible.iter().rposition(|n| n.kind == "handoff");
        let mut shown: Vec<usize> = Vec::new();
        if let Some(h) = handoff {
            shown.push(h);
        }
        if let Some(o) = visible.iter().rposition(|n| n.kind != "handoff")
            && handoff.is_none_or(|h| o > h)
        {
            shown.push(o);
        }
        shown.sort();
        for i in &shown {
            out.push(note(v, visible[*i], 600));
        }
        let more = t.notes.len() - shown.len();
        if more > 0 {
            out.push(format!("--- {more} more notes (detail:\"full\")"));
        }
    }
    out.join("\n")
}

/// `error <CODE>: <message>`, the hint, and for `E_STALE` the current G-block.
pub fn error(v: &View, e: &Error) -> String {
    let mut s = format!("error {}: {}", e.code_str(), e.message);
    if let Some(cur) = &e.current {
        s.push('\n');
        s.push_str(&g_block(v, cur));
    }
    if let Some(h) = &e.hint {
        s.push_str(&format!("\nhint: {h}"));
    }
    s
}

fn status_text(s: &StatusChange) -> String {
    if s.changed() {
        format!(
            "status {}->{}",
            s.from.as_deref().unwrap_or("null"),
            s.to.as_deref().unwrap_or("null")
        )
    } else {
        format!("status stays {}", s.to.as_deref().unwrap_or("null"))
    }
}

/// `create`.
pub fn create(v: &View, r: &CreateResult) -> String {
    let mut s = format!("created {}", t_line(v, &r.ticket));
    if let Some(l) = r.claimed_lease_s {
        s.push_str(&format!(
            "\nclaimed (lease {})",
            format_dur(u64::from(l) * 1000)
        ));
    }
    s
}

/// The body of a write: `updated <id>: <items>`, resolutions, new conflicts.
pub fn update(v: &View, r: &UpdateResult) -> String {
    write_body(v, &r.write, r.ticket.as_ref().is_some_and(|t| t.deleted))
}

fn write_body(v: &View, w: &WriteDto, deleted: bool) -> String {
    let id = w.ticket.as_deref().unwrap_or("");
    let mut lines = Vec::new();
    if w.items.is_empty() {
        lines.push(format!("updated {id}: nothing changed"));
    } else {
        lines.push(format!("updated {id}: {}", w.items.join("; ")));
    }
    for r in &w.resolved {
        if r.skipped {
            lines.push(format!("skipped {}: {}", r.conflict, r.effect));
        } else {
            lines.push(format!(
                "resolved {} ({}: {})",
                r.conflict, r.choice, r.effect
            ));
        }
    }
    for c in &w.new_conflicts {
        lines.push(c_line(v, c, deleted));
    }
    lines.join("\n")
}

/// `comment`.
pub fn comment(id: &str, kind: &str) -> String {
    format!("noted {id} ({kind})")
}

/// `claim`: the claim line, then the sync line of mcp.md 3.5 if it applies.
pub fn claim(v: &View, r: &ClaimResult) -> String {
    match &r.sync {
        Some(s) => format!("{}\n{}", claim_line(v, r), s.line()),
        None => claim_line(v, r),
    }
}

/// The first line of `claim`.
fn claim_line(v: &View, r: &ClaimResult) -> String {
    let lease = format_dur(u64::from(r.lease_s) * 1000);
    let local = if r.local_until_sync {
        ", local until sync"
    } else {
        ""
    };
    let id = &r.ticket.id;
    match &r.claim {
        ClaimKind::Renewed => format!("renewed {id} (lease {lease}{local})"),
        ClaimKind::TookOver { from } => {
            format!(
                "took over {id} from {} (lease {lease}{local})",
                v.actor(from)
            )
        }
        ClaimKind::Claimed => match &r.status {
            Some(s) if s.changed() => {
                format!("claimed {id} ({}, lease {lease}{local})", status_text(s))
            }
            _ => format!("claimed {id} (lease {lease}{local})"),
        },
    }
}

/// `release`.
pub fn release(r: &ReleaseResult) -> String {
    format!("released {} ({})", r.ticket.id, status_text(&r.status))
}

/// `handoff`.
pub fn handoff(v: &View, r: &HandoffResult) -> String {
    let mut s = format!("handoff saved on {}", r.ticket.id);
    if let Some(st) = &r.released {
        s.push_str(&format!("; released ({})", status_text(st)));
    } else if let Some(holder) = &r.not_released {
        match holder {
            Some(h) => s.push_str(&format!("; not released: held by {}", v.actor(h))),
            None => s.push_str("; not released: not held"),
        }
    }
    if let Some(st) = &r.status
        && st.changed()
    {
        s.push_str(&format!("; {}", status_text(st)));
    }
    s
}

/// `next` without `claim`.
pub fn next(v: &View, r: &NextResult) -> String {
    let mut lines = Vec::new();
    if !r.holding.is_empty() {
        lines.push(format!("you hold: {}", r.holding.join(", ")));
    }
    if r.ready == 0 {
        lines.push(r.why_none.clone().unwrap_or_else(|| "ready 0".into()));
    } else {
        lines.push(format!("ready {}, showing {}:", r.ready, r.tickets.len()));
        for t in &r.tickets {
            lines.push(t_line(v, t));
            if v.full {
                lines.push(format!("  {}", meta_line(v, t)));
            }
        }
    }
    for t in &r.stale {
        lines.push(t_line_stale(v, t));
        if v.full {
            lines.push(format!("  {}", meta_line(v, t)));
        }
    }
    lines.join("\n")
}

/// `next` with `claim`.
pub fn next_claim(v: &View, r: &NextClaimResult) -> String {
    let mut lines = Vec::new();
    let others: Vec<&String> = r
        .holding
        .iter()
        .filter(|h| r.claim.as_ref().is_none_or(|c| &c.ticket.id != *h))
        .collect();
    if !others.is_empty() {
        lines.push(format!(
            "you hold: {}",
            others
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    match (&r.claim, &r.ticket) {
        (Some(c), Some(t)) => {
            lines.push(format!("{}; {} more ready", claim_line(v, c), r.ready));
            if let Some(s) = &c.sync {
                lines.push(s.line());
            }
            lines.push(g_block(v, t));
        }
        _ => lines.push(r.why_none.clone().unwrap_or_else(|| "ready 0".into())),
    }
    lines.join("\n")
}

/// `search`.
pub fn search(v: &View, r: &SearchResult, query: Option<&str>, offset: usize) -> String {
    let mut lines = vec![format!(
        "{} of {}{}:",
        r.tickets.len(),
        r.total,
        query
            .map(|q| format!(" for {}", json(&serde_json::Value::String(q.into()))))
            .unwrap_or_default()
    )];
    for t in &r.tickets {
        lines.push(t_line(v, t));
        if v.full {
            lines.push(format!("  {}", meta_line(v, t)));
        }
    }
    let shown = offset + r.tickets.len();
    if shown < r.total {
        lines.push(format!("more: offset {shown}"));
    }
    lines.join("\n")
}

/// `ask_human`.
pub fn ask(r: &AskResult) -> String {
    let mut s = format!(
        "asked {} (in the human's inbox); you get a notice when it is answered",
        r.ask.short
    );
    if let (Some(b), Some(t)) = (&r.blocked, &r.ask.ticket)
        && b.changed()
    {
        s.push_str(&format!(
            "; {t} status {}->{}",
            b.from.as_deref().unwrap_or("null"),
            b.to.as_deref().unwrap_or("null")
        ));
    }
    s
}

/// `resume`.
pub fn resume(v: &View, r: &ResumeResult) -> String {
    let mut lines = Vec::new();
    let model = r
        .model
        .as_ref()
        .map(|m| format!(" (model {m})"))
        .unwrap_or_default();
    lines.push(format!(
        "you: {}{model}; project {} ({}), {}",
        r.actor,
        r.project,
        r.prefix,
        if r.trusted { "trusted" } else { "untrusted" }
    ));
    if r.held.is_empty() {
        lines.push("held 0 (call next for work)".into());
    } else {
        lines.push(format!("held {}:", r.held.len()));
    }
    for h in &r.held {
        let gblock = h.full.as_deref().filter(|_| v.full);
        match gblock {
            Some(t) => lines.push(g_block(v, t)),
            None => lines.push(t_line(v, &h.ticket)),
        }
        let state = match h.claim_state.as_str() {
            "held" => {
                let left = h
                    .ticket
                    .claim
                    .as_ref()
                    .map(|c| format_dur(c.expires_ms.saturating_sub(v.now_ms)))
                    .unwrap_or_default();
                format!(
                    "lease {left} left ({})",
                    v.actor(h.claim_actor.as_deref().unwrap_or(""))
                )
            }
            "expired" => {
                let ago = h
                    .ticket
                    .claim
                    .as_ref()
                    .map(|c| format_dur(v.now_ms.saturating_sub(c.expires_ms)))
                    .unwrap_or_default();
                format!("lease expired {ago} ago")
            }
            _ => match &h.released {
                Some(t) => format!("released {}", v.time(t)),
                None => "released".into(),
            },
        };
        lines.push(format!("  {state}"));
        if gblock.is_some() {
            continue;
        }
        if let Some(n) = &h.handoff {
            for l in note(v, n, 400).lines() {
                lines.push(format!("  {l}"));
            }
        }
    }
    if !r.asks.is_empty() {
        lines.push(format!("asks {}:", r.asks.len()));
        for a in &r.asks {
            lines.push(q_line(v, a));
        }
    }
    if !r.conflicts.is_empty() {
        let max = if v.full { usize::MAX } else { 10 };
        lines.push(format!("conflicts {}:", r.conflicts.len()));
        for c in r.conflicts.iter().take(max) {
            lines.push(c_line(v, c, false));
        }
        if r.conflicts.len() > max {
            lines.push(format!("+{} more", r.conflicts.len() - max));
        }
    }
    if !r.trusted {
        lines.push("context: withheld (project not trusted)".into());
    } else if let Some(c) = r
        .context
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
    {
        lines.push(format!("context ({} chars):", c.chars().count()));
        lines.push(c.to_string());
    }
    for (t, s) in &r.other_sessions {
        lines.push(format!(
            "hint: {t} is held by {}; if that session has ended, continue with claim \
             {{\"id\":\"{t}\",\"takeover\":true}}",
            v.actor(s)
        ));
    }
    lines.join("\n")
}

/// Lines of one side of a hunk in `get` of a conflict, cut at this many characters (compact).
const HUNK_LINE: usize = 60;
/// Lines per side of a hunk (compact).
const HUNK_LINES: usize = 6;
/// Hunks of a description conflict (compact).
const HUNKS: usize = 3;

/// One side of an overlapping hunk: `  <label>| <line>`, at most 6 lines (compact), the 6th
/// then `... +<n> more lines`; `(no lines)` for an empty side.
fn hunk_side(v: &View, out: &mut Vec<String>, label: &str, lines: &[String]) {
    let prefix = format!("  {label:<4}|");
    if lines.is_empty() {
        out.push(format!("{prefix} (no lines)"));
        return;
    }
    let cut_at = if v.full || lines.len() <= HUNK_LINES {
        lines.len()
    } else {
        HUNK_LINES - 1
    };
    for l in &lines[..cut_at] {
        let l = if v.full { l.clone() } else { cut(l, HUNK_LINE) };
        if l.is_empty() {
            out.push(prefix.clone());
        } else {
            out.push(format!("{prefix} {l}"));
        }
    }
    if cut_at < lines.len() {
        out.push(format!("{prefix} ... +{} more lines", lines.len() - cut_at));
    }
}

/// The choices line of `get` of a conflict (mcp.md 5.2).
fn choices(c: &ConflictDto) -> String {
    match c.kind.as_str() {
        "claim" => return "keep | dismiss".into(),
        "create" => return "keep | edit".into(),
        _ => {}
    }
    let ours: Vec<&str> = c
        .candidates
        .iter()
        .filter(|x| x.ours)
        .map(|x| x.label.as_str())
        .collect();
    let theirs: Vec<&str> = c
        .candidates
        .iter()
        .filter(|x| !x.ours)
        .map(|x| x.label.as_str())
        .collect();
    let mut parts = vec!["keep".to_string()];
    let mut covered: Vec<&str> = Vec::new();
    if let [o] = ours.as_slice() {
        parts.push(format!("ours ({o})"));
        covered.push(o);
    }
    if let [t] = theirs.as_slice() {
        parts.push(format!("theirs ({t})"));
        covered.push(t);
    }
    let rest: Vec<&str> = c
        .candidates
        .iter()
        .map(|x| x.label.as_str())
        .filter(|l| !covered.contains(l))
        .collect();
    if !rest.is_empty() {
        parts.push(format!("pick ({})", rest.join(", ")));
    }
    parts.push("edit".into());
    parts.join(" | ")
}

/// A conflict in detail (`get` of a conflict, mcp.md 5.2): its C-line; for `field` one line per
/// candidate with its full value; for `desc` the overlapping hunks and the revision note (full
/// detail adds both versions' texts); then the choices and a ready-to-use `update` call.
/// `deleted` is whether the ticket is deleted now, when the conflict has no `detail`.
pub fn conflict_detail(v: &View, c: &ConflictDto, deleted: bool) -> String {
    let deleted = c.detail.as_ref().map_or(deleted, |d| d.deleted);
    let mut lines = vec![c_line(v, c, deleted)];
    if c.kind == "cycle" {
        lines.push("remove a dependency to break the cycle: update deps [\"-<id>\"]".into());
        return lines.join("\n");
    }
    match (c.kind.as_str(), &c.detail) {
        ("field", _) => {
            for cand in &c.candidates {
                lines.push(format!(
                    "  {}{} {} by {} {}",
                    cand.label,
                    if cand.ours { "*" } else { "" },
                    json(cand.value.as_ref().unwrap_or(&serde_json::Value::Null)),
                    v.actor(&cand.actor),
                    v.time(&cand.hlc)
                ));
            }
        }
        ("desc", Some(d)) => {
            let labels: Vec<&str> = c.candidates.iter().map(|x| x.label.as_str()).collect();
            let first = labels.first().copied().unwrap_or("a");
            let last = labels.last().copied().unwrap_or("b");
            let n = d.hunks.len();
            let max = if v.full { usize::MAX } else { HUNKS };
            for (i, h) in d.hunks.iter().take(max).enumerate() {
                lines.push(format!("overlap {} of {n}, near line {}:", i + 1, h.line));
                hunk_side(v, &mut lines, "base", &h.base);
                for (k, side) in h.sides.iter().enumerate() {
                    let label = if k == 0 { first } else { last };
                    hunk_side(v, &mut lines, label, side);
                }
            }
            if n > max {
                lines.push(format!("+{} more hunks", n - max));
            }
            let held = format!(
                "the description now holds {last}'s hunk{}",
                if n == 1 { "" } else { "s" }
            );
            match &d.revision_note {
                Some(note) => {
                    lines.push(format!("{held}; {first}'s full text is note {note}"));
                }
                None if n > 0 => lines.push(held),
                None => {}
            }
            if v.full {
                for (label, text) in &d.texts {
                    lines.push(format!("--- version {label}"));
                    lines.push(text.trim_end_matches('\n').to_string());
                }
            }
        }
        _ => {}
    }
    if c.resolved {
        return lines.join("\n");
    }
    lines.push(format!("choices: {}", choices(c)));
    lines.push(format!(
        "hint: update {{\"id\":\"{}\",\"resolve\":[\"{}\"],\"choice\":\"keep\"}}",
        c.ticket, c.id
    ));
    lines.join("\n")
}

/// `! untrusted: ...` (mcp.md 4.5).
pub fn untrusted_line(project: &str, manifest_dir: &str) -> String {
    format!(
        "! untrusted: project {project} is not trusted on this machine; writes and the project \
         context are disabled. Ask the human to run \"matyan trust\" in {manifest_dir}."
    )
}

/// `! sync_refused: ...` (mcp.md 4.5).
pub fn sync_refused_line(invalid: usize) -> String {
    format!(
        "! sync_refused: the last fetch brought {invalid} invalid change files; nothing was \
         merged and local data is safe. Ask the human to run \"matyan doctor\"."
    )
}

/// `! sync_stale: ...` (mcp.md 4.5): `last fetch <dur> ago`, or `no fetch yet`.
pub fn sync_stale_line(last_fetch_age_ms: Option<u64>, not_pushed: u64) -> String {
    let when = match last_fetch_age_ms {
        Some(ms) => format!("last fetch {} ago", format_dur(ms)),
        None => "no fetch yet".into(),
    };
    format!(
        "! sync_stale: {when}; {not_pushed} local changes not pushed. Call sync when convenient."
    )
}

/// `! sync_failed: ...` (mcp.md 4.5).
pub fn sync_failed_line(reason: &str) -> String {
    format!("! sync_failed: {reason}; your claim is local only until the next sync.")
}

/// The line that ends a response's notices when more are queued than it sends.
pub fn notices_held_line(n: usize) -> String {
    format!("! more: {n} notices held for the next call")
}

/// What a response body showed: unresolved conflicts as C-lines and answered asks as Q-lines.
/// They count as delivered notices (mcp.md 4.5).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shown {
    pub conflicts: std::collections::BTreeSet<String>,
    /// Ask op IDs.
    pub answered: std::collections::BTreeSet<String>,
}

impl Shown {
    /// The unresolved conflicts a G-block shows (at most 5 in compact), and in full detail its
    /// answered asks.
    pub fn g_block(&mut self, v: &View, t: &TicketFull) {
        let max = if v.full { usize::MAX } else { 5 };
        self.conflicts.extend(
            t.conflicts
                .iter()
                .filter(|c| !c.resolved)
                .take(max)
                .map(|c| c.id.clone()),
        );
        if v.full {
            self.asks(&t.asks);
        }
    }

    /// The answered asks among `asks`.
    pub fn asks(&mut self, asks: &[AskDto]) {
        self.answered.extend(
            asks.iter()
                .filter(|a| a.answer.is_some())
                .map(|a| a.id.clone()),
        );
    }

    /// The unresolved conflicts among `cs`.
    pub fn conflicts<'a>(&mut self, cs: impl IntoIterator<Item = &'a ConflictDto>) {
        self.conflicts
            .extend(cs.into_iter().filter(|c| !c.resolved).map(|c| c.id.clone()));
    }

    /// What `resume` shows: its first 10 conflicts (all in full detail), the answered asks,
    /// and in full detail the tickets' G-blocks.
    pub fn resume(&mut self, v: &View, r: &ResumeResult) {
        let max = if v.full { usize::MAX } else { 10 };
        self.conflicts(r.conflicts.iter().take(max));
        self.asks(&r.asks);
        if v.full {
            for h in &r.held {
                if let Some(t) = &h.full {
                    self.g_block(v, t);
                }
            }
        }
    }

    /// What a sync report shows: its first 5 new conflicts.
    pub fn sync(&mut self, r: &crate::sync::SyncReport) {
        self.conflicts(r.new_conflicts.iter().take(5));
    }

    /// What an error shows: the current G-block of `E_STALE` (compact).
    pub fn error(&mut self, v: &View, e: &Error) {
        if let Some(t) = &e.current {
            let compact = View {
                full: false,
                ..v.clone()
            };
            self.g_block(&compact, t);
        }
    }
}

/// An event notice line of mcp.md 4.5, with its `! ` prefix.
pub fn notice_line(v: &View, n: &Notice) -> String {
    let subject = n.subject.as_deref().unwrap_or("");
    match n.kind.as_str() {
        "conflict" => match &n.conflict {
            Some(c) => format!("! conflict {}", c_line(v, c, false)),
            None => format!("! conflict {subject}"),
        },
        "changed" => format!(
            "! changed {subject} by {}: {}",
            v.actor(n.actor.as_deref().unwrap_or("")),
            n.items.join("; ")
        ),
        "answered" => {
            let ticket = n
                .ask
                .as_ref()
                .and_then(|a| a.ticket.as_ref())
                .map(|t| format!(" {t}"))
                .unwrap_or_default();
            let text = n
                .ask
                .as_ref()
                .and_then(|a| a.answer.as_ref())
                .map(|a| {
                    let t: String = a.text.chars().take(200).collect();
                    json(&serde_json::Value::String(t))
                })
                .unwrap_or_default();
            format!(
                "! answered {subject}{ticket} by {}: {text}",
                v.actor(n.actor.as_deref().unwrap_or(""))
            )
        }
        "claim_lost" => {
            let who = v.actor(n.actor.as_deref().unwrap_or(""));
            let what = match n.reason.as_deref() {
                Some("earlier_claim") => format!("{who} holds it (earlier claim)."),
                Some("released") => format!("{who} released it."),
                _ => format!("{who} took it over."),
            };
            format!(
                "! claim_lost {subject}: {what} Stop working on it; your notes and changes are \
                 kept."
            )
        }
        _ => format!("! {} {subject}: {}", n.kind, n.message),
    }
}
