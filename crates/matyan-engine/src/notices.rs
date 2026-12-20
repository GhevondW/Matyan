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
    /// Notices beyond the 10 a response sends, held for the next one (mcp.md 4.5). The MCP
    /// server holds them in memory; the CLI keeps them here.
    #[serde(default)]
    pub held: Vec<HeldNotice>,
    /// The state notices sent, by kind, with the state they were sent for (mcp.md 4.5: sent
    /// once when the state starts or changes).
    #[serde(default)]
    pub states_sent: BTreeMap<String, String>,
}

/// The notice kinds of mcp.md 4.5, in the order a response sends them. Other kinds (engine
/// warnings such as `clock_skew`) come after them, in arrival order.
pub const NOTICE_ORDER: [&str; 10] = [
    "untrusted",
    "sync_refused",
    "claim_lost",
    "lease_expired",
    "conflict",
    "changed",
    "answered",
    "view_rejected",
    "sync_failed",
    "sync_stale",
];

/// At most this many notices per response (mcp.md 4.5).
pub const NOTICES_PER_RESPONSE: usize = 10;

/// The position of a notice kind in [`NOTICE_ORDER`]; other kinds after them.
pub fn notice_rank(kind: &str) -> usize {
    NOTICE_ORDER
        .iter()
        .position(|k| *k == kind)
        .unwrap_or(NOTICE_ORDER.len())
}

/// A notice line waiting to be sent, with its kind (for the order).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldNotice {
    pub kind: String,
    pub line: String,
    /// Held back from an earlier response: such notices come first (mcp.md 4.5).
    #[serde(default)]
    pub held: bool,
}

/// The notice lines of one response (mcp.md 4.5): notices held from an earlier response first,
/// then the new ones, each group in table order (stable within a kind); at most 10, then
/// `! more: <n> notices held for the next call` when more are queued. Returns the lines to send
/// and the notices held for the next response, marked `held`.
pub fn arrange_notices(mut pending: Vec<HeldNotice>) -> (Vec<String>, Vec<HeldNotice>) {
    pending.sort_by_key(|n| (!n.held, notice_rank(&n.kind)));
    let mut held = pending.split_off(pending.len().min(NOTICES_PER_RESPONSE));
    for n in &mut held {
        n.held = true;
    }
    let mut lines: Vec<String> = pending.into_iter().map(|n| n.line).collect();
    if !held.is_empty() {
        lines.push(crate::compact::notices_held_line(held.len()));
    }
    (lines, held)
}

/// A state notice that applies now (mcp.md 4.5): `untrusted`, `sync_refused` or `sync_stale`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateNotice {
    pub kind: String,
    /// What the state is; the notice is sent again when this changes.
    pub state: String,
    /// The whole line, `! <kind>: ...`.
    pub line: String,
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

    /// Whether a state notice is due (mcp.md 4.5): its state started or changed since it was
    /// last sent. `sync_stale` is sent once per session. Records it as sent.
    pub fn state_due(&mut self, n: &StateNotice) -> bool {
        let due = match self.states_sent.get(&n.kind) {
            None => true,
            Some(_) if n.kind == "sync_stale" => false,
            Some(prev) => *prev != n.state,
        };
        if due {
            self.states_sent.insert(n.kind.clone(), n.state.clone());
        }
        due
    }

    /// Clears the record of a state notice whose state ended (so it is sent again when it
    /// starts again). `sync_stale` stays sent for the session.
    pub fn state_ended(&mut self, kind: &str) {
        if kind != "sync_stale" {
            self.states_sent.remove(kind);
        }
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
    /// The state notices of mcp.md 4.5 that apply now: `untrusted`, then those of
    /// [`crate::SyncState::notices`] (`sync_refused`, `sync_stale`). Cheap: no refresh, no
    /// lock.
    pub fn state_notices(&mut self) -> Result<Vec<StateNotice>> {
        let mut out = Vec::new();
        if !self.is_trusted() {
            let project = self.project().to_string();
            let dir = self.locations().manifest_dir.display().to_string();
            out.push(StateNotice {
                kind: "untrusted".into(),
                line: crate::compact::untrusted_line(&project, &dir),
                state: format!("{project}\n{dir}"),
            });
        }
        let sync = self.sync_state()?;
        if let Some(r) = &sync.refused {
            out.push(StateNotice {
                kind: "sync_refused".into(),
                state: format!("{} {}", r.commit, r.files.len()),
                line: crate::compact::sync_refused_line(r.files.len()),
            });
        }
        if sync.stale {
            out.push(StateNotice {
                kind: "sync_stale".into(),
                state: String::new(),
                line: crate::compact::sync_stale_line(
                    sync.last_fetch_age_ms,
                    sync.pending + sync.unpushed,
                ),
            });
        }
        Ok(out)
    }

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
        // The index was rebuilt since the session last looked: every change has a new `seq`, so
        // "changed since" can't be told apart from the whole history. Conflicts are still
        // checked (delivered ones are remembered by ID); `changed` starts again from here.
        let rebuilt = !session.epoch.is_empty() && session.epoch != version.epoch;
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
            let changed = if rebuilt {
                Vec::new()
            } else {
                self.index.tickets_changed_since(since)?
            };
            for id in changed {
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
                    // Up to the `seq` recorded below: a change another process ingests while
                    // this runs is reported by the next call, not by both.
                    if seq > since && seq <= version.seq && actor != me {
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
