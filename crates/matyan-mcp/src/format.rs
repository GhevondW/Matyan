//! The response text (mcp.md section 4). Every line format the engine knows comes from
//! `matyan_engine::compact`, which the CLI's `--compact` prints too, so a tool and its CLI twin
//! answer byte for byte the same. This module adds what `compact` doesn't write: the bodies'
//! "shown" sets, the state notices, the `sync` body, the notice cap and the layout.

use matyan_engine::Error;
use matyan_engine::compact::{self, View};
use matyan_engine::dto::{AskDto, ConflictDto, TicketFull};
use matyan_engine::ops::{
    AskResult, ClaimResult, CreateResult, HandoffResult, ReleaseResult, UpdateResult,
};
use matyan_engine::read::{GetResult, ResumeResult, SearchResult};

use crate::backend::{NextReply, ProjectStatus, Shown, SyncReport, SyncStale};

/// Compact output cuts that this module applies itself (mcp.md sections 4.3 and 5).
pub mod limits {
    /// C-lines in a compact G-block.
    pub const GBLOCK_CONFLICTS: usize = 5;
    /// Q-lines in a compact G-block.
    pub const GBLOCK_ASKS: usize = 3;
    /// C-lines in `resume`.
    pub const RESUME_CONFLICTS: usize = 10;
    /// C-lines in `sync`.
    pub const SYNC_CONFLICTS: usize = 5;
    /// Notices per response.
    pub const NOTICES: usize = 10;
}

/// One tool's result, ready to render. One value per call, moved once: the size of the large
/// variants doesn't matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Reply {
    Next(NextReply),
    Get(GetResult),
    /// With the query and offset the header and `more:` line need.
    Search(SearchResult, Option<String>, usize),
    Claim(ClaimResult),
    Release(ReleaseResult),
    Create(CreateResult),
    Update(UpdateResult),
    /// A `comment`: its write and the note kind.
    Comment(UpdateResult, String),
    Handoff(HandoffResult),
    Resume(ResumeResult),
    AskHuman(AskResult),
    Sync(SyncReport),
}

fn shown_gblock(view: &View, t: &TicketFull, shown: &mut Shown) {
    let max = if view.full {
        usize::MAX
    } else {
        limits::GBLOCK_CONFLICTS
    };
    shown.conflicts.extend(
        t.conflicts
            .iter()
            .filter(|c| !c.resolved)
            .take(max)
            .map(|c| c.id.clone()),
    );
    if view.full {
        shown_asks(&t.asks, shown);
    }
}

fn shown_asks(asks: &[AskDto], shown: &mut Shown) {
    shown.answered.extend(
        asks.iter()
            .filter(|a| a.answer.is_some())
            .map(|a| a.id.clone()),
    );
}

fn shown_conflicts<'a>(cs: impl IntoIterator<Item = &'a ConflictDto>, shown: &mut Shown) {
    shown
        .conflicts
        .extend(cs.into_iter().filter(|c| !c.resolved).map(|c| c.id.clone()));
}

/// The body of a tool's result and what it showed. `view.full` is the call's `detail: "full"`.
pub fn body(view: &View, r: &Reply) -> (String, Shown) {
    let mut shown = Shown::default();
    let text = match r {
        Reply::Next(NextReply::List(n)) => compact::next(view, n),
        Reply::Next(NextReply::Claimed(n)) => {
            if let Some(t) = &n.ticket {
                shown_gblock(view, t, &mut shown);
            }
            compact::next_claim(view, n)
        }
        Reply::Get(GetResult::Ticket(t)) => {
            shown_gblock(view, t, &mut shown);
            compact::g_block(view, t)
        }
        Reply::Get(GetResult::Conflict(c)) => {
            shown_conflicts([c.as_ref()], &mut shown);
            compact::conflict_detail(view, c, false)
        }
        Reply::Get(GetResult::Ask(a)) => {
            shown_asks(std::slice::from_ref(a.as_ref()), &mut shown);
            // An ask is shown uncut (mcp.md section 5.2), as the CLI's `show` does.
            let full = View {
                full: true,
                ..view.clone()
            };
            compact::q_line(&full, a)
        }
        Reply::Search(s, query, offset) => compact::search(view, s, query.as_deref(), *offset),
        Reply::Claim(c) => compact::claim(view, c),
        Reply::Release(c) => compact::release(c),
        Reply::Create(c) => compact::create(view, c),
        Reply::Update(u) => {
            shown_conflicts(&u.write.new_conflicts, &mut shown);
            compact::update(view, u)
        }
        Reply::Comment(u, kind) => compact::comment(u.write.ticket.as_deref().unwrap_or(""), kind),
        Reply::Handoff(h) => compact::handoff(view, h),
        Reply::Resume(r) => {
            shown_conflicts(
                r.conflicts.iter().take(limits::RESUME_CONFLICTS),
                &mut shown,
            );
            shown_asks(&r.asks, &mut shown);
            compact::resume(view, r)
        }
        Reply::AskHuman(a) => compact::ask(a),
        Reply::Sync(s) => {
            if let SyncReport::Synced { new_conflicts, .. } = s {
                shown_conflicts(
                    new_conflicts.iter().take(limits::SYNC_CONFLICTS),
                    &mut shown,
                );
            }
            sync(view, s)
        }
    };
    (text, shown)
}

/// An error body: `error <CODE>: <message>`, the current G-block for `E_STALE`, the hint.
pub fn error(view: &View, e: &Error) -> (String, Shown) {
    let mut shown = Shown::default();
    if let Some(t) = &e.current {
        let compact_view = View {
            full: false,
            ..view.clone()
        };
        shown_gblock(&compact_view, t, &mut shown);
    }
    (compact::error(view, e), shown)
}

fn count(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// `sync` (mcp.md section 5.12).
pub fn sync(view: &View, r: &SyncReport) -> String {
    let mut lines: Vec<String> = Vec::new();
    match r {
        SyncReport::DirData => {
            lines.push("sync: not available for dir: data; nothing to do".into())
        }
        SyncReport::NoRemote { committed } => lines.push(format!(
            "committed {}; no remote configured, so nothing was fetched or pushed",
            count(*committed, "change")
        )),
        SyncReport::Synced {
            committed,
            pushed,
            received,
            received_tickets,
            new_conflicts,
        } => {
            let mut parts: Vec<String> = Vec::new();
            match (*committed, *pushed) {
                (0, true) => parts.push("pushed".into()),
                (0, false) => {}
                (n, true) => parts.push(format!("committed {}, pushed", count(n, "change"))),
                (n, false) => parts.push(format!("committed {}, not pushed", count(n, "change"))),
            }
            if *received > 0 {
                parts.push(format!(
                    "received {} on {}",
                    count(*received, "change"),
                    count(*received_tickets, "ticket")
                ));
            }
            if parts.is_empty() {
                parts.push("nothing to commit; up to date".into());
            }
            lines.push(format!("synced: {}", parts.join("; ")));
            let n = new_conflicts.len();
            if n > 0 {
                lines.push(format!("new conflicts {n}:"));
                for c in new_conflicts.iter().take(limits::SYNC_CONFLICTS) {
                    lines.push(compact::c_line(view, c, false));
                }
                if n > limits::SYNC_CONFLICTS {
                    lines.push(format!(
                        "+{} more (get <id> or ask the human to open the inbox)",
                        n - limits::SYNC_CONFLICTS
                    ));
                }
            }
        }
    }
    lines.join("\n")
}

// ------------------------------------------------------------------ notices

/// `! untrusted: ...` (mcp.md section 4.5).
pub fn untrusted(s: &ProjectStatus) -> String {
    format!(
        "! untrusted: project {} is not trusted on this machine; writes and the project context are disabled. Ask the human to run \"matyan trust\" in {}.",
        s.project, s.manifest_dir
    )
}

/// `! sync_refused: ...`.
pub fn sync_refused(invalid: usize) -> String {
    format!(
        "! sync_refused: the last fetch brought {invalid} invalid change files; nothing was merged and local data is safe. Ask the human to run \"matyan doctor\"."
    )
}

/// `! sync_stale: ...`.
pub fn sync_stale(s: &SyncStale) -> String {
    let when = match s.last_fetch_age_s {
        Some(age) => format!(
            "last fetch {} ago",
            matyan_engine::ops::format_dur(age * 1000)
        ),
        None => "no fetch yet".into(),
    };
    format!(
        "! sync_stale: {when}; {} local changes not pushed. Call sync when convenient.",
        s.unpushed
    )
}

/// `! sync_failed: ...`.
pub fn sync_failed(reason: &str) -> String {
    format!("! sync_failed: {reason}; your claim is local only until the next sync.")
}

/// The line that ends the notices when more are queued than one response sends.
pub fn notices_held(n: usize) -> String {
    format!("! more: {n} notices held for the next call")
}

/// The response layout of mcp.md section 4.4: notices, then the body (whose last lines are its
/// hints). Lines are joined by line feeds, with none at the end.
pub fn response(notices: &[String], body: &str) -> String {
    let mut lines: Vec<&str> = notices.iter().map(String::as_str).collect();
    if !body.is_empty() {
        lines.push(body);
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_bodies() {
        let v = View::new("laptop/a#s", 0);
        assert_eq!(
            sync(&v, &SyncReport::DirData),
            "sync: not available for dir: data; nothing to do"
        );
        assert_eq!(
            sync(&v, &SyncReport::NoRemote { committed: 1 }),
            "committed 1 change; no remote configured, so nothing was fetched or pushed"
        );
        let r = SyncReport::Synced {
            committed: 0,
            pushed: false,
            received: 0,
            received_tickets: 0,
            new_conflicts: vec![],
        };
        assert_eq!(sync(&v, &r), "synced: nothing to commit; up to date");
    }

    #[test]
    fn state_notices_are_ascii_and_exact() {
        let s = ProjectStatus {
            project: "matyan".into(),
            manifest_dir: "/src/matyan".into(),
            trusted: false,
            ..Default::default()
        };
        assert_eq!(
            untrusted(&s),
            "! untrusted: project matyan is not trusted on this machine; writes and the project context are disabled. Ask the human to run \"matyan trust\" in /src/matyan."
        );
        let stale = SyncStale {
            last_fetch_age_s: Some(26 * 3600),
            unpushed: 4,
        };
        assert_eq!(
            sync_stale(&stale),
            "! sync_stale: last fetch 1d ago; 4 local changes not pushed. Call sync when convenient."
        );
        assert!(sync_refused(3).is_ascii());
        assert_eq!(notices_held(2), "! more: 2 notices held for the next call");
        assert_eq!(response(&["! a".into()], "body"), "! a\nbody");
        assert_eq!(response(&[], "body"), "body");
    }
}
