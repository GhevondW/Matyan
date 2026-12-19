//! The human format (cli.md section 6): tables and labelled fields, local times.

use std::sync::OnceLock;

use matyan_engine::{
    AskDto, ConflictDto, InboxResult, NoteDto, ResumeResult, Ticket, TicketFull, format_dur,
};

/// The local UTC offset in minutes, from `date +%z` (std has no time zones). UTC if unknown.
fn local_offset_min() -> i64 {
    static OFFSET: OnceLock<i64> = OnceLock::new();
    *OFFSET.get_or_init(|| {
        if cfg!(windows) {
            return 0;
        }
        let out = std::process::Command::new("date")
            .arg("+%z")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output();
        let Ok(out) = out else { return 0 };
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if s.len() != 5 {
            return 0;
        }
        let sign = if s.starts_with('-') { -1 } else { 1 };
        let h: i64 = s[1..3].parse().unwrap_or(0);
        let m: i64 = s[3..5].parse().unwrap_or(0);
        sign * (h * 60 + m)
    })
}

/// `2026-12-20 09:12` in local time, from an HLC text or RFC 3339 time.
pub fn local_time(t: &str) -> String {
    let ms = parse_ms(t);
    match ms {
        Some(ms) => {
            let shifted = (ms as i64 + local_offset_min() * 60_000).max(0) as u64;
            let s = matyan_core::hlc::DateTime::from_ms(shifted);
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}",
                s.year, s.month, s.day, s.hour, s.minute
            )
        }
        None => t.to_string(),
    }
}

/// Milliseconds of an HLC text (`...Z/3`) or an RFC 3339 UTC time.
pub fn parse_ms(t: &str) -> Option<u64> {
    let base = t.split('/').next()?;
    let h: matyan_core::Hlc = format!("{base}/0").parse().ok()?;
    Some(h.wall_ms)
}

/// Pads columns to the widest cell; the last column is not padded.
pub fn table(rows: &[Vec<String>]) -> String {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut width = vec![0usize; cols];
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            width[i] = width[i].max(c.chars().count());
        }
    }
    let mut out = String::new();
    for r in rows {
        let mut line = String::new();
        for (i, c) in r.iter().enumerate() {
            if i + 1 == r.len() {
                line.push_str(c);
            } else {
                line.push_str(c);
                line.push_str(&" ".repeat(width[i] - c.chars().count() + 2));
            }
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

fn flags(t: &Ticket) -> String {
    let mut f = String::new();
    if t.open_conflicts > 0 {
        f.push('!');
    }
    if t.open_asks > 0 {
        f.push('?');
    }
    if !t.waiting_on.is_empty() {
        f.push('w');
    }
    if t.deleted {
        f.push('x');
    }
    f
}

fn held_by(t: &Ticket) -> String {
    match &t.claim {
        Some(c) if c.active => c.actor.clone(),
        Some(c) => format!("(expired) {}", c.actor),
        None => String::new(),
    }
}

/// The `list` table (cli.md 6.4).
pub fn ticket_table(tickets: &[Ticket], long: bool) -> String {
    let mut rows = vec![vec![
        "ID".to_string(),
        "STATUS".into(),
        "P".into(),
        "FLAGS".into(),
        "HELD BY".into(),
        "TITLE".into(),
    ]];
    for t in tickets {
        rows.push(vec![
            t.id.clone(),
            t.status.clone().unwrap_or_else(|| "-".into()),
            t.priority.map_or("-".into(), |p| p.to_string()),
            flags(t),
            held_by(t),
            t.title.clone(),
        ]);
    }
    if !long {
        return table(&rows);
    }
    let lines = table(&rows);
    let mut out = String::new();
    for (i, line) in lines.lines().enumerate() {
        out.push_str(line);
        out.push('\n');
        if i == 0 {
            continue;
        }
        let t = &tickets[i - 1];
        let mut extra = Vec::new();
        if !t.labels.is_empty() {
            extra.push(format!("labels {}", t.labels.join(",")));
        }
        if !t.deps.is_empty() {
            extra.push(format!("deps {}", t.deps.join(",")));
        }
        if let Some(a) = &t.assignee {
            extra.push(format!("assignee {a}"));
        }
        if let Some(u) = &t.updated {
            extra.push(format!("updated {} {}", local_time(&u.hlc), u.actor));
        }
        out.push_str(&format!("          {}\n", extra.join("  ")));
    }
    out
}

fn machine_of(actor: &str) -> &str {
    actor.split('/').next().unwrap_or(actor)
}

fn value_text(v: &Option<serde_json::Value>) -> String {
    match v {
        None | Some(serde_json::Value::Null) => "null".into(),
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// One conflict line, as in the inbox (cli.md 6.12).
pub fn conflict_line(c: &ConflictDto) -> String {
    if c.kind == "cycle" {
        let mut m = c.members.clone().unwrap_or_default();
        if let Some(f) = m.first().cloned() {
            m.push(f);
        }
        return format!("{}  {}  cycle  {}", c.id, c.ticket, m.join(" -> "));
    }
    let side = |cand: &matyan_engine::CandidateDto| {
        format!(
            "({}, {})",
            if cand.ours { "ours" } else { "theirs" },
            machine_of(&cand.actor)
        )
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
                .map(|cand| format!("{} {}", value_text(&cand.value), side(cand)))
                .collect();
            let now = c
                .result
                .as_ref()
                .and_then(|r| c.candidates.iter().find(|x| &x.op == r))
                .map(|x| value_text(&x.value))
                .unwrap_or_default();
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

/// The resolve commands that apply to a conflict.
pub fn fix_hint(c: &ConflictDto) -> String {
    match c.kind.as_str() {
        "cycle" => "fix it: remove a dependency with matyan update <id> --rm-dep <id>".into(),
        "claim" => format!("fix it: matyan resolve {} --keep | --dismiss", c.id),
        "create" => format!("fix it: matyan resolve {} --keep | --dismiss", c.id),
        _ => format!(
            "fix it: matyan resolve {} --keep | --ours | --theirs | --pick <label>",
            c.id
        ),
    }
}

fn note_block(n: &NoteDto) -> String {
    let mut s = format!("  {}  {}  {}\n", local_time(&n.hlc), n.actor, n.kind);
    for l in n.body.trim_end_matches('\n').lines() {
        s.push_str(&format!("    {l}\n"));
    }
    s
}

/// `show` of a ticket (cli.md 6.5).
pub fn show_ticket(t: &TicketFull, notes: &str) -> String {
    let k = &t.ticket;
    let mut s = format!("{}  {}\n", k.id, k.title);
    let status = format!(
        "{} ({})",
        k.status.as_deref().unwrap_or("-"),
        k.category.as_str()
    );
    let deps = if k.deps.is_empty() {
        "-".to_string()
    } else {
        k.deps
            .iter()
            .map(|d| {
                format!(
                    "{d} ({})",
                    k.dep_status.get(d).map(String::as_str).unwrap_or("?")
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    s.push_str(&format!(
        "  {:<10}{:<25}{:<10}{:<11}{:<6}{}\n",
        "status",
        status,
        "priority",
        k.priority.map_or("-".into(), |p| p.to_string()),
        "type",
        k.ticket_type.as_deref().unwrap_or("-")
    ));
    s.push_str(&format!(
        "  {:<10}{:<25}{:<10}{}\n",
        "labels",
        if k.labels.is_empty() {
            "-".to_string()
        } else {
            k.labels.join(", ")
        },
        "deps",
        deps
    ));
    if let Some(a) = &k.assignee {
        s.push_str(&format!("  {:<10}{a}\n", "assignee"));
    }
    if !k.links.is_empty() {
        s.push_str(&format!("  {:<10}{}\n", "links", k.links.join(", ")));
    }
    if !k.fields.is_empty() {
        let f: Vec<String> = k.fields.iter().map(|(n, v)| format!("{n}={v}")).collect();
        s.push_str(&format!("  {:<10}{}\n", "fields", f.join(", ")));
    }
    if let Some(c) = &k.claim {
        if c.active {
            s.push_str(&format!(
                "  claim     {} until {}\n",
                c.actor,
                local_time(&c.expires)
            ));
        } else {
            s.push_str(&format!(
                "  claim     {} (expired {})\n",
                c.actor,
                local_time(&c.expires)
            ));
        }
    }
    if let Some(c) = &k.created {
        s.push_str(&format!("  created   {} {}\n", local_time(&c.hlc), c.actor));
    }
    if let Some(u) = &k.updated {
        s.push_str(&format!(
            "  updated   {} {}      rev {}\n",
            local_time(&u.hlc),
            u.actor,
            k.rev.as_deref().unwrap_or("-")
        ));
    }
    if k.deleted {
        s.push_str("  deleted   yes (matyan update --restore undoes it)\n");
    }
    for c in t.conflicts.iter().filter(|c| !c.resolved) {
        s.push_str(&format!("  ! conflict {}\n", conflict_line(c)));
        s.push_str(&format!("    {}\n", fix_hint(c)));
    }
    for a in t.asks.iter().filter(|a| a.answer.is_none()) {
        s.push_str(&format!("  ? ask {}: {}\n", a.short, a.question));
    }
    s.push_str("\nDescription\n");
    if t.description.is_empty() {
        s.push_str("  (none)\n");
    } else {
        for l in t.description.trim_end_matches('\n').lines() {
            s.push_str(&format!("  {l}\n"));
        }
    }
    let shown: Vec<&NoteDto> = match notes {
        "none" => Vec::new(),
        "last" => {
            let mut v = Vec::new();
            let h = t.notes.iter().rposition(|n| n.kind == "handoff");
            if let Some(h) = h {
                v.push(h);
            }
            if let Some(o) = t.notes.iter().rposition(|n| n.kind != "handoff") {
                v.push(o);
            }
            v.sort();
            v.dedup();
            v.into_iter().map(|i| &t.notes[i]).collect()
        }
        _ => t.notes.iter().collect(),
    };
    if !shown.is_empty() {
        s.push_str("\nNotes\n");
        for n in shown {
            s.push_str(&note_block(n));
        }
    }
    s
}

/// `show` of a conflict: the candidates and the commands that apply.
pub fn show_conflict(c: &ConflictDto) -> String {
    let mut s = format!("{}\n", conflict_line(c));
    if c.kind == "cycle" {
        s.push_str("  a dependency cycle; remove one dependency to break it\n");
        return s;
    }
    let mut rows = vec![vec![
        "  LABEL".to_string(),
        "SIDE".into(),
        "VALUE".into(),
        "BY".into(),
        "WHEN".into(),
    ]];
    for cand in &c.candidates {
        rows.push(vec![
            format!("  {}", cand.label),
            if cand.ours { "ours" } else { "theirs" }.into(),
            match c.kind.as_str() {
                "field" => value_text(&cand.value),
                k => k.to_string(),
            },
            cand.actor.clone(),
            local_time(&cand.hlc),
        ]);
    }
    s.push_str(&table(&rows));
    if c.resolved {
        if let Some(r) = &c.resolved_by {
            s.push_str(&format!("  resolved by {} ({})\n", r.actor, r.op));
        }
    } else {
        s.push_str(&format!("  {}\n", fix_hint(c)));
    }
    s
}

/// `show` of an ask.
pub fn show_ask(a: &AskDto) -> String {
    let mut s = format!(
        "{}  {}  {}  {}\n  {}\n",
        a.short,
        a.ticket.as_deref().unwrap_or("-"),
        a.actor,
        local_time(&a.hlc),
        a.question
    );
    for (i, o) in a.options.iter().enumerate() {
        s.push_str(&format!("  {}) {o}\n", i + 1));
    }
    match &a.answer {
        Some(ans) => s.push_str(&format!(
            "  answer by {} {}: {}\n",
            ans.actor,
            local_time(&ans.hlc),
            ans.text
        )),
        None => s.push_str(&format!(
            "  not answered; matyan answer {} <text>\n",
            a.short
        )),
    }
    s
}

/// The inbox (cli.md 6.12).
pub fn inbox(i: &InboxResult, asks: bool, conflicts: bool, review: bool) -> String {
    let all = !asks && !conflicts && !review;
    let mut s = String::new();
    if all || asks {
        s.push_str(&format!("ASKS ({})\n", i.asks.len()));
        for a in &i.asks {
            s.push_str(&format!(
                "  {}  {}  {}  {}\n    {}\n",
                a.short,
                a.ticket.as_deref().unwrap_or("-"),
                a.actor,
                local_time(&a.hlc),
                a.question
            ));
            if !a.options.is_empty() {
                let o: Vec<String> = a
                    .options
                    .iter()
                    .enumerate()
                    .map(|(n, o)| format!("{}) {o}", n + 1))
                    .collect();
                s.push_str(&format!("    {}\n", o.join("   ")));
            }
        }
    }
    if all || conflicts {
        s.push_str(&format!("CONFLICTS ({})\n", i.conflicts.len()));
        for c in &i.conflicts {
            s.push_str(&format!("  {}\n", conflict_line(c)));
        }
    }
    if all || review {
        s.push_str(&format!("REVIEW ({})\n", i.review.len()));
        for t in &i.review {
            s.push_str(&format!(
                "  {}  p{}  {}\n",
                t.id,
                t.priority.map_or("-".into(), |p| p.to_string()),
                t.title
            ));
        }
    }
    s.push_str(
        "Answer: matyan answer <q> ...   Fix: matyan resolve <cf> ...   Review all: matyan ui \
         --inbox\n",
    );
    s
}

/// `resume` in the human format.
pub fn resume(r: &ResumeResult, now_ms: u64) -> String {
    let mut s = format!(
        "you: {}; project {} ({}), {}\n",
        r.actor,
        r.project,
        r.prefix,
        if r.trusted { "trusted" } else { "untrusted" }
    );
    if r.held.is_empty() {
        s.push_str("held 0 (matyan next for work)\n");
    } else {
        s.push_str(&format!("held {}:\n", r.held.len()));
    }
    for h in &r.held {
        let t = &h.ticket;
        let state = match h.claim_state.as_str() {
            "held" => format!(
                "lease {} left ({})",
                t.claim
                    .as_ref()
                    .map(|c| format_dur(c.expires_ms.saturating_sub(now_ms)))
                    .unwrap_or_default(),
                h.claim_actor.as_deref().unwrap_or("")
            ),
            "expired" => "lease expired".to_string(),
            _ => "released".to_string(),
        };
        s.push_str(&format!(
            "  {}  {}  {}  [{state}]\n",
            t.id,
            t.status.as_deref().unwrap_or("-"),
            t.title
        ));
        if let Some(n) = &h.handoff {
            s.push_str(&note_block(n).replace("\n  ", "\n      "));
        }
    }
    if !r.asks.is_empty() {
        s.push_str(&format!("asks {}:\n", r.asks.len()));
        for a in &r.asks {
            s.push_str(&format!(
                "  {}  {}  {}\n",
                a.short,
                if a.answer.is_some() {
                    "answered"
                } else {
                    "open"
                },
                a.question
            ));
        }
    }
    if !r.conflicts.is_empty() {
        s.push_str(&format!("conflicts {}:\n", r.conflicts.len()));
        for c in &r.conflicts {
            s.push_str(&format!("  {}\n", conflict_line(c)));
        }
    }
    match (&r.context, r.trusted) {
        (_, false) => s.push_str("context: withheld (project not trusted)\n"),
        (Some(c), true) => {
            s.push_str(&format!("context ({} chars):\n", c.chars().count()));
            s.push_str(c.trim_end_matches('\n'));
            s.push('\n');
        }
        (None, true) => {}
    }
    s
}
