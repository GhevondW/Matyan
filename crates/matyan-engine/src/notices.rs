//! Event notices for one agent session (mcp.md section 4.5; runtime.md section 14): what
//! changed for this session since it last looked.
//!
//! A [`SessionState`] holds what the MCP server keeps in memory per session (and the CLI keeps
//! in a session file): the tickets the session claimed during its lifetime, the tickets it
//! wrote to, its asks, description bases, and the index `seq` it last saw. After each refresh,
//! [`Engine::collect_notices`] compares and returns:
//!
//! - `claim_lost`: a ticket this session claimed is now held by someone else (an earlier claim
//!   from another machine, a takeover) or was force-released by another actor;
//! - `lease_expired`: this session's lease ran out and nobody else claimed the ticket;
//! - `conflict`: a new unresolved conflict on a ticket this session wrote to or claimed;
//! - `changed`: another actor changed a ticket this session holds right now (one notice per
//!   ticket and actor);
//! - `answered`: the human answered an ask of this session.
//!
//! State notices (`untrusted`, `sync_refused`, `sync_stale`) and `view_rejected` (from
//! [`Engine::take_view_reports`]) are the server's to add.

use std::collections::{BTreeMap, BTreeSet};

use matyan_core::{ChangeRecord, TicketId};
use serde::{Deserialize, Serialize};

use crate::dto::{AskDto, ConflictDto};
use crate::error::Result;
use crate::open::Engine;
use crate::read::ask_dto;

/// A claim this session made, as last seen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionClaim {
    /// HLC text of the claim.
    pub since: String,
    /// The lease the session last used, in seconds.
    pub lease_s: u32,
}

/// What a session remembers between calls.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionState {
    /// The session's actor ID.
    pub actor: String,
    /// The index `seq` the session last saw (0: not yet).
    pub last_seq: u64,
    /// The index `epoch` of `last_seq`.
    pub epoch: String,
    /// Tickets this session claimed and still counts as its own.
    pub claims: BTreeMap<String, SessionClaim>,
    /// Tickets this session wrote to or claimed.
    pub touched: BTreeSet<String>,
    /// Ask op IDs of this session.
    pub asks: BTreeSet<String>,
    /// Asks whose answer was delivered.
    pub answered: BTreeSet<String>,
    /// Conflicts delivered (in a notice or a response body).
    pub delivered: BTreeSet<String>,
    /// The description head this session last saw, per ticket (mcp.md 3.6).
    pub desc_bases: BTreeMap<String, Option<String>>,
    /// The model given to `resume`, if any.
    pub model: Option<String>,
}

impl SessionState {
    pub fn new(actor: impl Into<String>) -> Self {
        SessionState {
            actor: actor.into(),
            ..SessionState::default()
        }
    }

    /// Records a claim (or renewal) by this session.
    pub fn record_claim(&mut self, ticket: &str, since: &str, lease_s: u32) {
        self.claims.insert(
            ticket.to_string(),
            SessionClaim {
                since: since.to_string(),
                lease_s,
            },
        );
        self.touched.insert(ticket.to_string());
    }

    /// Records that this session released a ticket.
    pub fn record_release(&mut self, ticket: &str) {
        self.claims.remove(ticket);
    }

    /// Records a write to a ticket.
    pub fn record_write(&mut self, ticket: &str) {
        self.touched.insert(ticket.to_string());
    }

    /// Records an ask by this session.
    pub fn record_ask(&mut self, ask: &str) {
        self.asks.insert(ask.to_string());
    }

    /// Records the description head shown to this session.
    pub fn record_desc_base(&mut self, ticket: &str, head: Option<&str>) {
        self.desc_bases
            .insert(ticket.to_string(), head.map(str::to_string));
    }

    /// Marks conflicts as delivered (shown in a response body).
    pub fn record_delivered<'a>(&mut self, ids: impl IntoIterator<Item = &'a str>) {
        self.delivered.extend(ids.into_iter().map(str::to_string));
    }

    /// The base for a full description replacement (mcp.md 3.6): the head this session last saw,
    /// or `None` (use the current head) if it never saw the description.
    pub fn desc_base(&self, ticket: &str) -> Option<Option<matyan_core::ChangeId>> {
        self.desc_bases.get(ticket).map(|h| {
            h.as_deref()
                .and_then(|h| matyan_core::ChangeId::parse(h).ok())
        })
    }
}

/// One event notice.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Notice {
    /// `claim_lost`, `lease_expired`, `conflict`, `changed` or `answered`.
    pub kind: String,
    /// The ticket, conflict or ask it is about.
    pub subject: Option<String>,
    /// The line of mcp.md 4.5 without the `! <kind> <subject>: ` prefix, for clients that don't
    /// format their own.
    pub message: String,
    /// `claim_lost`: who holds it now (or released it); `changed`: who changed it.
    pub actor: Option<String>,
    /// `claim_lost`: `earlier_claim`, `takeover` or `released`.
    pub reason: Option<String>,
    /// `lease_expired`: when the lease ran out, RFC 3339.
    pub at: Option<String>,
    /// `changed`: the items (`status a->b`, ...).
    pub items: Vec<String>,
    pub conflict: Option<ConflictDto>,
    pub ask: Option<AskDto>,
}

impl Notice {
    fn new(kind: &str, subject: Option<String>, message: String) -> Self {
        Notice {
            kind: kind.into(),
            subject,
            message,
            actor: None,
            reason: None,
            at: None,
            items: Vec::new(),
            conflict: None,
            ask: None,
        }
    }
}

impl Engine {
    /// The event notices for `session` since it last looked; updates `session`. The first call
    /// of a new session (`last_seq == 0`) only records where it starts. Call it after the
    /// operation's refresh (for example right after the tool call).
    pub fn collect_notices(&mut self, session: &mut SessionState) -> Result<Vec<Notice>> {
        let version = self.index.version()?;
        if session.actor.is_empty() {
            session.actor = self.actor.id();
        }
        let me = session.actor.clone();
        let mut out = Vec::new();
        let now = self.clock.now_ms();
        let rule = self.lease_rule;
        let since = if session.epoch == version.epoch {
            session.last_seq
        } else {
            0
        };
        let fresh = session.last_seq == 0 && session.epoch.is_empty();
        let ctx = self.read_ctx()?;

        // Claims: lost or expired.
        let claimed: Vec<String> = session.claims.keys().cloned().collect();
        for t in claimed {
            let Ok(id) = TicketId::parse(&t) else {
                continue;
            };
            let info = self.index.summary(&id)?.and_then(|s| s.claim);
            match info {
                Some(c) if c.holder == me => {
                    if !c.is_active(now, rule) {
                        let at = matyan_store::fsutil::format_utc(c.until_ms(rule));
                        let mut n = Notice::new(
                            "lease_expired",
                            Some(t.clone()),
                            format!(
                                "your claim ran out at {}; claim it again to keep it.",
                                short_time(&at)
                            ),
                        );
                        n.at = Some(at);
                        out.push(n);
                        session.claims.remove(&t);
                    }
                }
                Some(c) => {
                    let mine_since: Option<matyan_core::Hlc> =
                        session.claims.get(&t).and_then(|s| s.since.parse().ok());
                    let earlier = mine_since.is_some_and(|m| c.since < m);
                    let (reason, text) = if earlier {
                        (
                            "earlier_claim",
                            format!("{} holds it (earlier claim).", c.holder),
                        )
                    } else {
                        ("takeover", format!("{} took it over.", c.holder))
                    };
                    let mut n = Notice::new(
                        "claim_lost",
                        Some(t.clone()),
                        format!("{text} Stop working on it; your notes and changes are kept."),
                    );
                    n.actor = Some(c.holder.clone());
                    n.reason = Some(reason.into());
                    out.push(n);
                    session.claims.remove(&t);
                }
                None => {
                    // Released: by this session (no notice), or forced by another actor.
                    let releaser = self.last_releaser(&id)?;
                    if let Some(r) = releaser.filter(|r| r != &me) {
                        let mut n = Notice::new(
                            "claim_lost",
                            Some(t.clone()),
                            format!(
                                "{r} released it. Stop working on it; your notes and changes are \
                                 kept."
                            ),
                        );
                        n.actor = Some(r);
                        n.reason = Some("released".into());
                        out.push(n);
                    }
                    session.claims.remove(&t);
                }
            }
        }

        if !fresh {
            // New conflicts on tickets this session touched.
            let new_conflicts = self.index.conflicts(&matyan_index::ConflictQuery {
                since_seq: Some(since),
                ..Default::default()
            })?;
            for c in new_conflicts {
                if session.touched.contains(c.ticket.as_str()) && !session.delivered.contains(&c.id)
                {
                    let dto = self.conflict_dto(&ctx, &c)?;
                    let mut n = Notice::new("conflict", Some(c.id.clone()), c.id.clone());
                    n.conflict = Some(dto);
                    session.delivered.insert(c.id.clone());
                    out.push(n);
                }
            }

            // Changes by others on tickets held right now.
            for id in self.index.tickets_changed_since(since)? {
                let held = ctx
                    .summaries
                    .get(&id)
                    .is_some_and(|s| s.claimed_by_at(now, rule) == Some(me.as_str()));
                if !held {
                    continue;
                }
                let changes = self.index.changes_for_ticket(&id)?;
                let mut new_by: BTreeMap<String, Vec<usize>> = BTreeMap::new();
                for (i, c) in changes.iter().enumerate() {
                    let seq = self.index.change_file(&c.id)?.map(|f| f.seq).unwrap_or(0);
                    let actor = c.change.actor.id();
                    if seq > since && actor != me {
                        new_by.entry(actor).or_default().push(i);
                    }
                }
                let after = crate::fold::fold_ticket(&id, &changes);
                for (actor, idx) in new_by {
                    let before_set: Vec<ChangeRecord> = changes
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| !idx.contains(i))
                        .map(|(_, c)| c.clone())
                        .collect();
                    let before = crate::fold::fold_ticket(&id, &before_set);
                    let items = crate::diff::diff_items(&before, &after);
                    if items.is_empty() {
                        continue;
                    }
                    let mut n = Notice::new(
                        "changed",
                        Some(id.to_string()),
                        format!("by {actor}: {}", items.join("; ")),
                    );
                    n.actor = Some(actor);
                    n.items = items;
                    out.push(n);
                }
            }
        }

        // Answers to this session's asks.
        for a in &ctx.asks {
            let key = a.id.to_string();
            if let Some(ans) = &a.answer
                && session.asks.contains(&key)
                && !session.answered.contains(&key)
            {
                let dto = ask_dto(a);
                let text: String = ans.text.chars().take(200).collect();
                let mut n = Notice::new(
                    "answered",
                    Some(dto.short.clone()),
                    format!(
                        "{}by {}: {}",
                        a.ticket
                            .as_ref()
                            .map(|t| format!("{t} "))
                            .unwrap_or_default(),
                        ans.actor,
                        serde_json::to_string(&text).unwrap_or_default()
                    ),
                );
                n.actor = Some(ans.actor.clone());
                n.ask = Some(dto);
                session.answered.insert(key);
                out.push(n);
            }
        }

        session.last_seq = version.seq;
        session.epoch = version.epoch;
        Ok(out)
    }

    /// The actor of the last `release` op on a ticket.
    fn last_releaser(&self, id: &TicketId) -> Result<Option<String>> {
        let changes = self.index.changes_for_ticket(id)?;
        Ok(changes
            .iter()
            .rev()
            .find(|c| {
                c.change
                    .ops
                    .iter()
                    .any(|o| matches!(o, matyan_core::Op::Release { ticket, .. } if ticket == id))
            })
            .map(|c| c.change.actor.id()))
    }
}

/// `MM-DDTHH:MMZ` from an RFC 3339 time.
fn short_time(rfc: &str) -> String {
    if rfc.len() >= 16 {
        format!("{}Z", &rfc[5..16])
    } else {
        rfc.to_string()
    }
}
