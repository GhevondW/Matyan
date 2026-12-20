//! The response text (mcp.md section 4). Every line comes from `matyan_engine::compact`, which
//! the CLI's `--compact` prints too, so a tool and its CLI twin answer byte for byte the same:
//! the bodies, what they showed ([`Shown`]), the notice lines. This module picks the body of
//! each reply and lays out the response.

use matyan_engine::Error;
use matyan_engine::compact::{self, View};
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
    pub const NOTICES: usize = matyan_engine::notices::NOTICES_PER_RESPONSE;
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

/// The body of a tool's result and what it showed. `view.full` is the call's `detail: "full"`.
pub fn body(view: &View, r: &Reply) -> (String, Shown) {
    let mut shown = Shown::default();
    let text = match r {
        Reply::Next(NextReply::List(n)) => compact::next(view, n),
        Reply::Next(NextReply::Claimed(n)) => {
            if let Some(t) = &n.ticket {
                shown.g_block(view, t);
            }
            compact::next_claim(view, n)
        }
        Reply::Get(GetResult::Ticket(t)) => {
            shown.g_block(view, t);
            compact::g_block(view, t)
        }
        Reply::Get(GetResult::Conflict(c)) => {
            shown.conflicts([c.as_ref()]);
            compact::conflict_detail(view, c, false)
        }
        Reply::Get(GetResult::Ask(a)) => {
            shown.asks(std::slice::from_ref(a.as_ref()));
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
            shown.conflicts(&u.write.new_conflicts);
            compact::update(view, u)
        }
        Reply::Comment(u, kind) => compact::comment(u.write.ticket.as_deref().unwrap_or(""), kind),
        Reply::Handoff(h) => compact::handoff(view, h),
        Reply::Resume(r) => {
            shown.resume(view, r);
            compact::resume(view, r)
        }
        Reply::AskHuman(a) => compact::ask(a),
        Reply::Sync(s) => {
            shown.sync(s);
            sync(view, s)
        }
    };
    (text, shown)
}

/// An error body: `error <CODE>: <message>`, the current G-block for `E_STALE`, the hint.
pub fn error(view: &View, e: &Error) -> (String, Shown) {
    let mut shown = Shown::default();
    shown.error(view, e);
    (compact::error(view, e), shown)
}

/// `sync` (mcp.md section 5.12): the engine's report, as `matyan sync --compact` prints it.
pub fn sync(view: &View, r: &SyncReport) -> String {
    r.compact_text(view)
}

// ------------------------------------------------------------------ notices

/// `! untrusted: ...` (mcp.md section 4.5).
pub fn untrusted(s: &ProjectStatus) -> String {
    compact::untrusted_line(&s.project, &s.manifest_dir)
}

/// `! sync_refused: ...`.
pub fn sync_refused(invalid: usize) -> String {
    compact::sync_refused_line(invalid)
}

/// `! sync_stale: ...`.
pub fn sync_stale(s: &SyncStale) -> String {
    compact::sync_stale_line(s.last_fetch_age_s.map(|a| a * 1000), s.unpushed as u64)
}

/// `! sync_failed: ...`.
pub fn sync_failed(reason: &str) -> String {
    compact::sync_failed_line(reason)
}

/// The line that ends the notices when more are queued than one response sends.
pub fn notices_held(n: usize) -> String {
    compact::notices_held_line(n)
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
        let dir = SyncReport {
            mode: "dir".into(),
            ..SyncReport::default()
        };
        assert_eq!(
            sync(&v, &dir),
            "sync: not available for dir: data; nothing to do"
        );
        let no_remote = SyncReport {
            mode: "branch".into(),
            status: matyan_engine::SyncStatus::CommittedOnly,
            committed: 1,
            push_requested: true,
            ..SyncReport::default()
        };
        assert_eq!(
            sync(&v, &no_remote),
            "committed 1 change; no remote configured, so nothing was fetched or pushed"
        );
        let up_to_date = SyncReport {
            mode: "branch".into(),
            remote: Some("origin".into()),
            push_requested: true,
            ..SyncReport::default()
        };
        assert_eq!(
            sync(&v, &up_to_date),
            "synced: nothing to commit; up to date"
        );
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
