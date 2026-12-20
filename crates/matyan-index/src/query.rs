//! Queries for the CLI, MCP and TUI: lists, ready work, search, conflicts, the inbox, notes,
//! counts and dependencies.

use std::collections::BTreeSet;

use matyan_core::{Ask, Conflict, ConflictKind, Hlc, Note, TicketId};
use rusqlite::Row;
use rusqlite::types::Value as SqlValue;
use serde::{Deserialize, Serialize};

use crate::category::Category;
use crate::changes::{hlc_from, json_list};
use crate::db::{Index, from_sql_int, sql_int};
use crate::error::{Result, bad};
use crate::tickets::conflict_from_row;

/// How "claimed right now" is judged at query time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseRule {
    /// format.md 8.6: the claim holds while `now_ms < expires_ms`, where `expires_ms` is
    /// computed by the fold in HLC time.
    #[default]
    Hlc,
    /// Also bounded by the local clock: the claim ends at the earlier of `expires_ms` and
    /// "when this replica first stored the claiming change, plus the lease". A change stamped
    /// far in the future then cannot hold a lease much longer than its length
    /// (ARCHITECTURE.md, Unresolved item 4).
    LocalBounded,
}

/// The current claim of a ticket, as the fold left it. Whether it holds *now* is
/// [`ClaimInfo::is_active`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimInfo {
    /// The holder's actor ID.
    pub holder: String,
    pub since: Hlc,
    /// The fold's lease end, in HLC time (milliseconds since the Unix epoch).
    pub expires_ms: u64,
    /// The lease end on the local clock: this replica's `ingested_ms` of the claiming change
    /// plus the lease. `None` if that change is not stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_expires_ms: Option<u64>,
}

impl ClaimInfo {
    /// When the claim ends under `rule`.
    pub fn until_ms(&self, rule: LeaseRule) -> u64 {
        match (rule, self.local_expires_ms) {
            (LeaseRule::LocalBounded, Some(local)) => local.min(self.expires_ms),
            _ => self.expires_ms,
        }
    }

    /// Whether the claim holds at `now_ms`.
    pub fn is_active(&self, now_ms: u64, rule: LeaseRule) -> bool {
        now_ms < self.until_ms(rule)
    }
}

/// A compact view of one ticket, for lists, boards and search results.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketSummary {
    pub id: TicketId,
    pub title: String,
    pub status: Option<String>,
    pub category: Category,
    /// 0 (most urgent) to 4; 2 when never set.
    pub priority: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub ticket_type: Option<String>,
    /// False for a ticket with ops but no `create` yet.
    pub exists: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    /// The fold's claim, which may have expired: see [`TicketSummary::claimed_by_at`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<ClaimInfo>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deps: Vec<TicketId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<Hlc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated: Option<Hlc>,
    /// Unresolved conflicts of every kind, `claim` included.
    pub open_conflicts: u32,
    /// The `seq` of the ingest that last changed this ticket.
    pub seq: u64,
}

impl TicketSummary {
    /// The holder's actor ID if the claim holds at `now_ms`.
    pub fn claimed_by_at(&self, now_ms: u64, rule: LeaseRule) -> Option<&str> {
        self.claim
            .as_ref()
            .filter(|c| c.is_active(now_ms, rule))
            .map(|c| c.holder.as_str())
    }
}

/// A claim condition of [`ListQuery`], judged at [`ListQuery::now_ms`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ClaimFilter {
    #[default]
    Any,
    /// Claimed right now by anyone.
    Claimed,
    /// Not claimed right now.
    Unclaimed,
    /// Claimed right now by this actor ID.
    By(String),
    /// Not claimed right now by anyone but this actor ID (`next`: "not claimed right now by
    /// someone else").
    AvailableTo(String),
}

/// The order of a list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Sort {
    /// Priority (2 when never set, like [`TicketSummary::priority`]), then created HLC, then
    /// ID.
    #[default]
    Priority,
    /// The order of ready work (`next`, format.md 8.9): priority, with a ticket that has none
    /// after 4, then the total order of the first `create` op (HLC, replica, change ID, op
    /// index), so tickets created in one change keep their array order. The same order as
    /// `matyan_core::query::work_order_key`.
    Work,
    /// Created HLC, then ID.
    Created,
    /// Most recently updated first.
    UpdatedDesc,
    Id,
}

/// The filters of [`Index::list`]. Every filter that is set must hold. The default lists
/// every existing, non-deleted ticket by priority.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListQuery {
    /// Only these exact statuses.
    pub statuses: Option<BTreeSet<String>>,
    /// Only these categories.
    pub categories: Option<BTreeSet<Category>>,
    /// Only tickets with this label.
    pub label: Option<String>,
    pub assignee: Option<String>,
    pub ticket_type: Option<String>,
    pub claim: ClaimFilter,
    /// "Now" for [`ListQuery::claim`], in milliseconds since the Unix epoch.
    pub now_ms: u64,
    pub lease_rule: LeaseRule,
    /// Only tickets each of whose dependencies is an existing ticket that is deleted or in
    /// category `done` or `cancelled` (format.md 8.9). A dependency on a ticket the index does
    /// not know, or on one with ops but no `create`, blocks.
    pub deps_done: bool,
    /// Only tickets with at least one unresolved conflict.
    pub with_open_conflicts: bool,
    /// Only tickets whose row changed after this `seq`.
    pub changed_since: Option<u64>,
    /// Only these IDs.
    pub ids: Option<Vec<TicketId>>,
    /// Full-text condition: every word must match (as a prefix) the title, description, notes
    /// or labels. Text with no word matches nothing.
    pub text: Option<String>,
    pub include_deleted: bool,
    /// Include tickets with ops but no `create`.
    pub include_uncreated: bool,
    pub sort: Sort,
    pub limit: Option<usize>,
    pub offset: usize,
}

/// The parameters of [`Index::ready`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadyQuery {
    /// The asking actor: tickets it holds right now stay in the list. `None` excludes every
    /// ticket claimed right now.
    pub actor: Option<String>,
    pub now_ms: u64,
    pub lease_rule: LeaseRule,
    pub limit: Option<usize>,
}

/// One search result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    pub ticket: TicketSummary,
    /// Relevance: higher is better (the negated FTS5 `bm25`, with the title weighted 4 times
    /// the body).
    pub score: f64,
    /// A short excerpt with the matches in `[` `]`.
    pub snippet: String,
}

/// The filters of [`Index::conflicts`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConflictQuery {
    pub include_resolved: bool,
    /// Only these kinds; `None` for all.
    pub kinds: Option<BTreeSet<ConflictKind>>,
    pub ticket: Option<TicketId>,
    /// Only conflicts first found by an ingest after this `seq` (the "new conflicts" of a sync
    /// or a notice).
    pub since_seq: Option<u64>,
}

/// The stored parts of the inbox (format.md 8.9). Dependency cycles are derived by the caller
/// from [`Index::dep_edges`].
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Inbox {
    /// Unanswered asks, in HLC order.
    pub asks: Vec<Ask>,
    /// Unresolved conflicts except kind `claim`, of tickets that exist (deleted or not), by
    /// ticket.
    pub conflicts: Vec<Conflict>,
    /// Existing, non-deleted tickets in category `review`, by priority.
    pub review: Vec<TicketSummary>,
}

/// The filters of [`Index::notes`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NoteQuery {
    pub ticket: Option<TicketId>,
    pub kind: Option<String>,
    pub actor: Option<String>,
    pub limit: Option<usize>,
}

/// A note with its ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketNote {
    pub ticket: TicketId,
    pub note: Note,
}

/// The number of existing, non-deleted tickets with one status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusCount {
    pub status: Option<String>,
    pub category: Category,
    pub count: u64,
}

const SUMMARY_COLS: &str = r#"t.id, t.title, t.status, t.category, t.priority, t.assignee, t.type,
    t."exists", t.deleted, t.holder, t.holder_since_wall, t.holder_since_counter,
    t.lease_expires_ms, t.holder_local_expires_ms, t.labels, t.deps, t.created_wall,
    t.created_counter, t.updated_wall, t.updated_counter, t.open_conflicts, t.seq"#;

/// Reads the [`SUMMARY_COLS`] starting at column 0.
fn summary_from_row(r: &Row<'_>) -> Result<TicketSummary> {
    let opt_hlc = |w: Option<i64>, c: Option<i64>| match (w, c) {
        (Some(w), Some(c)) => Some(hlc_from(w, c)),
        _ => None,
    };
    let claim = match r.get::<_, Option<String>>(9)? {
        Some(holder) => Some(ClaimInfo {
            holder,
            since: hlc_from(
                r.get::<_, Option<i64>>(10)?.unwrap_or(0),
                r.get::<_, Option<i64>>(11)?.unwrap_or(0),
            ),
            expires_ms: from_sql_int(r.get::<_, Option<i64>>(12)?.unwrap_or(0)),
            local_expires_ms: r.get::<_, Option<i64>>(13)?.map(from_sql_int),
        }),
        None => None,
    };
    let labels: Vec<String> = serde_json::from_str(&r.get::<_, String>(14)?)?;
    let deps: Vec<String> = serde_json::from_str(&r.get::<_, String>(15)?)?;
    let category: String = r.get(3)?;
    Ok(TicketSummary {
        id: TicketId::parse(&r.get::<_, String>(0)?).map_err(bad)?,
        title: r.get(1)?,
        status: r.get(2)?,
        category: Category::parse(&category)
            .ok_or_else(|| bad(format!("unknown category {category:?}")))?,
        priority: r.get(4)?,
        assignee: r.get(5)?,
        ticket_type: r.get(6)?,
        exists: r.get(7)?,
        deleted: r.get(8)?,
        claim,
        labels,
        deps: deps
            .iter()
            .map(|d| TicketId::parse(d).map_err(bad))
            .collect::<Result<_>>()?,
        created: opt_hlc(r.get(16)?, r.get(17)?),
        updated: opt_hlc(r.get(18)?, r.get(19)?),
        open_conflicts: u32::try_from(r.get::<_, i64>(20)?).unwrap_or(u32::MAX),
        seq: from_sql_int(r.get(21)?),
    })
}

/// An FTS5 query from free text: each word that has a letter or digit becomes a quoted prefix
/// phrase, joined with AND (or OR). `None` if no word is left.
pub(crate) fn fts_query(text: &str, any: bool) -> Option<String> {
    let terms: Vec<String> = text
        .split_whitespace()
        .filter(|t| t.chars().any(char::is_alphanumeric))
        .map(|t| format!("\"{}\" *", t.replace('"', "\"\"")))
        .collect();
    if terms.is_empty() {
        None
    } else {
        Some(terms.join(if any { " OR " } else { " AND " }))
    }
}

/// The SQL condition "the claim of `t` holds at the bound `now`", with one parameter.
fn active_claim_sql(rule: LeaseRule) -> &'static str {
    match rule {
        LeaseRule::Hlc => "(t.holder IS NOT NULL AND t.lease_expires_ms > ?)",
        LeaseRule::LocalBounded => {
            "(t.holder IS NOT NULL AND min(t.lease_expires_ms, \
             coalesce(t.holder_local_expires_ms, t.lease_expires_ms)) > ?)"
        }
    }
}

/// A WHERE clause under construction, with anonymous `?` parameters in order.
#[derive(Default)]
struct Filter {
    conds: Vec<String>,
    params: Vec<SqlValue>,
}

impl Filter {
    fn add(&mut self, cond: impl Into<String>, params: impl IntoIterator<Item = SqlValue>) {
        self.conds.push(cond.into());
        self.params.extend(params);
    }

    fn sql(&self) -> String {
        if self.conds.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", self.conds.join(" AND "))
        }
    }
}

fn text(s: &str) -> SqlValue {
    SqlValue::Text(s.to_string())
}

fn int(v: u64) -> SqlValue {
    SqlValue::Integer(sql_int(v))
}

impl Index {
    /// Tickets matching `query`, as summaries.
    pub fn list(&self, query: &ListQuery) -> Result<Vec<TicketSummary>> {
        let mut f = Filter::default();
        if !query.include_deleted {
            f.add("t.deleted = 0", []);
        }
        if !query.include_uncreated {
            f.add(r#"t."exists" = 1"#, []);
        }
        if let Some(statuses) = &query.statuses {
            f.add(
                "t.status IN (SELECT value FROM json_each(?))",
                [SqlValue::Text(json_list(statuses)?)],
            );
        }
        if let Some(categories) = &query.categories {
            f.add(
                "t.category IN (SELECT value FROM json_each(?))",
                [SqlValue::Text(json_list(
                    categories.iter().map(Category::as_str),
                )?)],
            );
        }
        if let Some(label) = &query.label {
            f.add(
                "EXISTS (SELECT 1 FROM ticket_sets s WHERE s.ticket = t.id \
                 AND s.field = 'labels' AND s.value = ?)",
                [text(label)],
            );
        }
        if let Some(assignee) = &query.assignee {
            f.add("t.assignee = ?", [text(assignee)]);
        }
        if let Some(ticket_type) = &query.ticket_type {
            f.add("t.type = ?", [text(ticket_type)]);
        }
        let active = active_claim_sql(query.lease_rule);
        let now = int(query.now_ms);
        match &query.claim {
            ClaimFilter::Any => {}
            ClaimFilter::Claimed => f.add(active, [now]),
            ClaimFilter::Unclaimed => f.add(format!("NOT {active}"), [now]),
            ClaimFilter::By(actor) => {
                f.add(format!("t.holder = ? AND {active}"), [text(actor), now])
            }
            ClaimFilter::AvailableTo(actor) => f.add(
                format!("(NOT {active} OR t.holder = ?)"),
                [now, text(actor)],
            ),
        }
        if query.deps_done {
            // A dependency blocks unless it names an existing ticket (one with a `create`) that
            // is deleted or closed; an unknown or uncreated ticket blocks (format.md 8.9).
            f.add(
                r#"NOT EXISTS (SELECT 1 FROM ticket_sets s LEFT JOIN tickets d ON d.id = s.value
                 WHERE s.ticket = t.id AND s.field = 'deps'
                 AND (d.id IS NULL OR d."exists" = 0
                      OR (d.deleted = 0 AND d.category NOT IN ('done', 'cancelled'))))"#,
                [],
            );
        }
        if query.with_open_conflicts {
            f.add("t.open_conflicts > 0", []);
        }
        if let Some(seq) = query.changed_since {
            f.add("t.seq > ?", [int(seq)]);
        }
        if let Some(ids) = &query.ids {
            f.add(
                "t.id IN (SELECT value FROM json_each(?))",
                [SqlValue::Text(json_list(ids.iter().map(TicketId::as_str))?)],
            );
        }
        if let Some(t) = &query.text {
            let Some(q) = fts_query(t, false) else {
                return Ok(Vec::new());
            };
            f.add(
                "t.rid IN (SELECT rowid FROM search WHERE search MATCH ?)",
                [SqlValue::Text(q)],
            );
        }
        let order = match query.sort {
            Sort::Priority => {
                "t.priority, t.created_wall IS NULL, t.created_wall, t.created_counter, t.id"
            }
            // `t.priority` is 2 for "never set", so the set value comes from the stored state;
            // `created_op` is `<change ID>/<index>`.
            Sort::Work => {
                "CASE WHEN json_type(t.state, '$.fields.priority.value') = 'integer' \
                   THEN json_extract(t.state, '$.fields.priority.value') ELSE 5 END, \
                 t.created_wall IS NULL, t.created_wall, t.created_counter, \
                 coalesce(json_extract(t.state, '$.created_replica'), ''), \
                 substr(t.created_op, 1, instr(t.created_op, '/') - 1), \
                 CAST(substr(t.created_op, instr(t.created_op, '/') + 1) AS INTEGER), t.id"
            }
            Sort::Created => "t.created_wall IS NULL, t.created_wall, t.created_counter, t.id",
            Sort::UpdatedDesc => "t.updated_wall DESC, t.updated_counter DESC, t.id",
            Sort::Id => "t.id",
        };
        let sql = format!(
            "SELECT {SUMMARY_COLS} FROM tickets t {} ORDER BY {order} LIMIT ? OFFSET ?",
            f.sql()
        );
        let mut params = f.params;
        params.push(SqlValue::Integer(
            query.limit.map_or(-1, |l| sql_int(l as u64)),
        ));
        params.push(int(query.offset as u64));
        self.conn
            .prepare_cached(&sql)?
            .query_and_then(rusqlite::params_from_iter(params), summary_from_row)?
            .collect()
    }

    /// Ready work (format.md 8.9, `next`): existing, non-deleted tickets in category `todo`
    /// whose dependencies are all existing tickets that are deleted, `done` or `cancelled`,
    /// not claimed right now by anyone but `query.actor`; in [`Sort::Work`] order.
    pub fn ready(&self, query: &ReadyQuery) -> Result<Vec<TicketSummary>> {
        self.list(&ListQuery {
            categories: Some(BTreeSet::from([Category::Todo])),
            deps_done: true,
            claim: match &query.actor {
                Some(actor) => ClaimFilter::AvailableTo(actor.clone()),
                None => ClaimFilter::Unclaimed,
            },
            now_ms: query.now_ms,
            lease_rule: query.lease_rule,
            limit: query.limit,
            sort: Sort::Work,
            ..ListQuery::default()
        })
    }

    /// Existing, non-deleted tickets in these exact statuses, by priority.
    pub fn tickets_in_statuses<I, S>(&self, statuses: I) -> Result<Vec<TicketSummary>>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.list(&ListQuery {
            statuses: Some(statuses.into_iter().map(Into::into).collect()),
            ..ListQuery::default()
        })
    }

    /// The summary of one ticket (deleted and uncreated tickets included).
    pub fn summary(&self, id: &TicketId) -> Result<Option<TicketSummary>> {
        Ok(self.summaries(std::slice::from_ref(id))?.into_iter().next())
    }

    /// The summaries of these tickets, in the given order; unknown IDs are left out.
    pub fn summaries(&self, ids: &[TicketId]) -> Result<Vec<TicketSummary>> {
        let found = self.list(&ListQuery {
            ids: Some(ids.to_vec()),
            include_deleted: true,
            include_uncreated: true,
            sort: Sort::Id,
            ..ListQuery::default()
        })?;
        Ok(ids
            .iter()
            .filter_map(|id| found.iter().find(|s| &s.id == id).cloned())
            .collect())
    }

    /// Full-text search over titles, descriptions, notes and labels of existing, non-deleted
    /// tickets, best match first. Every word must match (as a prefix); if that finds nothing and
    /// there are several words, any word may match. Text with no word finds nothing.
    pub fn search(&self, text: &str, limit: usize) -> Result<Vec<SearchHit>> {
        self.read(|ix| {
            let Some(all) = fts_query(text, false) else {
                return Ok(Vec::new());
            };
            let hits = ix.search_fts(&all, limit)?;
            if !hits.is_empty() || text.split_whitespace().count() < 2 {
                return Ok(hits);
            }
            match fts_query(text, true) {
                Some(any) => ix.search_fts(&any, limit),
                None => Ok(hits),
            }
        })
    }

    fn search_fts(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let sql = format!(
            "SELECT {SUMMARY_COLS}, bm25(search, 0.0, 4.0, 1.0) AS bm25_score, \
             snippet(search, -1, '[', ']', '...', 12) \
             FROM search JOIN tickets t ON t.rid = search.rowid \
             WHERE search MATCH ?1 AND t.deleted = 0 AND t.\"exists\" = 1 \
             ORDER BY bm25_score, t.id LIMIT ?2"
        );
        self.conn
            .prepare_cached(&sql)?
            .query_and_then(
                rusqlite::params![query, sql_int(limit as u64)],
                |r| -> Result<SearchHit> {
                    Ok(SearchHit {
                        ticket: summary_from_row(r)?,
                        score: -r.get::<_, f64>(22)?,
                        snippet: r.get(23)?,
                    })
                },
            )?
            .collect()
    }

    /// Stored conflicts across the project, by ticket, then in the order the fold recorded them.
    pub fn conflicts(&self, query: &ConflictQuery) -> Result<Vec<Conflict>> {
        self.conflicts_filtered(query, false)
    }

    /// [`Index::conflicts`]; with `existing_only`, only conflicts of tickets that exist (have a
    /// `create`), deleted or not.
    fn conflicts_filtered(
        &self,
        query: &ConflictQuery,
        existing_only: bool,
    ) -> Result<Vec<Conflict>> {
        let mut f = Filter::default();
        if existing_only {
            f.add(
                r#"EXISTS (SELECT 1 FROM tickets t WHERE t.id = c.ticket AND t."exists" = 1)"#,
                [],
            );
        }
        if !query.include_resolved {
            f.add("c.resolved_by IS NULL", []);
        }
        if let Some(kinds) = &query.kinds {
            f.add(
                "c.kind IN (SELECT value FROM json_each(?))",
                [SqlValue::Text(json_list(
                    kinds.iter().map(ConflictKind::as_str),
                )?)],
            );
        }
        if let Some(ticket) = &query.ticket {
            f.add("c.ticket = ?", [text(ticket.as_str())]);
        }
        if let Some(seq) = query.since_seq {
            f.add("c.seq > ?", [int(seq)]);
        }
        let sql = format!(
            "SELECT c.id, c.ticket, c.kind, c.field, c.candidates, c.result_op, c.resolved_by \
             FROM conflicts c {} ORDER BY c.ticket, c.ord",
            f.sql()
        );
        self.conn
            .prepare_cached(&sql)?
            .query_and_then(rusqlite::params_from_iter(f.params), conflict_from_row)?
            .collect()
    }

    /// The stored parts of the inbox, from one snapshot.
    pub fn inbox(&self) -> Result<Inbox> {
        self.read(|ix| {
            Ok(Inbox {
                asks: ix.asks(true)?,
                // format.md 8.9: conflicts of tickets that exist, deleted or not.
                conflicts: ix.conflicts_filtered(
                    &ConflictQuery {
                        kinds: Some(BTreeSet::from([
                            ConflictKind::Field,
                            ConflictKind::Desc,
                            ConflictKind::Delete,
                            ConflictKind::Create,
                        ])),
                        ..ConflictQuery::default()
                    },
                    true,
                )?,
                review: ix.list(&ListQuery {
                    categories: Some(BTreeSet::from([Category::Review])),
                    ..ListQuery::default()
                })?,
            })
        })
    }

    /// Notes across tickets, newest first.
    pub fn notes(&self, query: &NoteQuery) -> Result<Vec<TicketNote>> {
        let mut f = Filter::default();
        if let Some(ticket) = &query.ticket {
            f.add("ticket = ?", [text(ticket.as_str())]);
        }
        if let Some(kind) = &query.kind {
            f.add("kind = ?", [text(kind)]);
        }
        if let Some(actor) = &query.actor {
            f.add("actor_id = ?", [text(actor)]);
        }
        let sql = format!(
            "SELECT ticket, op_id, hlc_wall, hlc_counter, actor_id, kind, body FROM notes {} \
             ORDER BY hlc_wall DESC, hlc_counter DESC, ticket, ord DESC LIMIT ?",
            f.sql()
        );
        let mut params = f.params;
        params.push(SqlValue::Integer(
            query.limit.map_or(-1, |l| sql_int(l as u64)),
        ));
        self.conn
            .prepare_cached(&sql)?
            .query_and_then(
                rusqlite::params_from_iter(params),
                |r| -> Result<TicketNote> {
                    Ok(TicketNote {
                        ticket: TicketId::parse(&r.get::<_, String>(0)?).map_err(bad)?,
                        note: Note {
                            id: r.get(1)?,
                            hlc: hlc_from(r.get(2)?, r.get(3)?),
                            actor: r.get(4)?,
                            kind: r.get(5)?,
                            body: r.get(6)?,
                        },
                    })
                },
            )?
            .collect()
    }

    /// Counts of existing, non-deleted tickets by status (no status first).
    pub fn status_counts(&self) -> Result<Vec<StatusCount>> {
        self.conn
            .prepare_cached(
                r#"SELECT status, category, count(*) FROM tickets
                   WHERE deleted = 0 AND "exists" = 1
                   GROUP BY status, category ORDER BY status, category"#,
            )?
            .query_and_then([], |r| -> Result<StatusCount> {
                let category: String = r.get(1)?;
                Ok(StatusCount {
                    status: r.get(0)?,
                    category: Category::parse(&category)
                        .ok_or_else(|| bad(format!("unknown category {category:?}")))?,
                    count: from_sql_int(r.get(2)?),
                })
            })?
            .collect()
    }

    /// Reverse dependencies: existing, non-deleted tickets that depend on `id`, sorted.
    pub fn dependents(&self, id: &TicketId) -> Result<Vec<TicketId>> {
        self.conn
            .prepare_cached(
                r#"SELECT s.ticket FROM ticket_sets s JOIN tickets t ON t.id = s.ticket
                   WHERE s.field = 'deps' AND s.value = ?1 AND t.deleted = 0 AND t."exists" = 1
                   ORDER BY s.ticket"#,
            )?
            .query_and_then([id.as_str()], |r| -> Result<TicketId> {
                TicketId::parse(&r.get::<_, String>(0)?).map_err(bad)
            })?
            .collect()
    }

    /// Every dependency edge `(ticket, depends_on)` between existing, non-deleted tickets,
    /// sorted: the graph in which the caller finds `cycle` conflicts (format.md 8.9).
    pub fn dep_edges(&self) -> Result<Vec<(TicketId, TicketId)>> {
        self.conn
            .prepare_cached(
                r#"SELECT s.ticket, s.value FROM ticket_sets s
                   JOIN tickets a ON a.id = s.ticket JOIN tickets b ON b.id = s.value
                   WHERE s.field = 'deps' AND a.deleted = 0 AND a."exists" = 1
                     AND b.deleted = 0 AND b."exists" = 1
                   ORDER BY s.ticket, s.value"#,
            )?
            .query_and_then([], |r| -> Result<(TicketId, TicketId)> {
                Ok((
                    TicketId::parse(&r.get::<_, String>(0)?).map_err(bad)?,
                    TicketId::parse(&r.get::<_, String>(1)?).map_err(bad)?,
                ))
            })?
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts_queries_quote_words_and_drop_punctuation() {
        assert_eq!(fts_query("  ", false), None);
        assert_eq!(fts_query("- ! ...", false), None);
        assert_eq!(
            fts_query("fold \"engine\" mt-7f3k9", false).unwrap(),
            r#""fold" * AND """engine""" * AND "mt-7f3k9" *"#
        );
        assert_eq!(fts_query("a b", true).unwrap(), r#""a" * OR "b" *"#);
    }

    #[test]
    fn lease_rules() {
        let c = ClaimInfo {
            holder: "x".into(),
            since: Hlc::new(0, 0),
            expires_ms: 1000,
            local_expires_ms: Some(400),
        };
        assert!(c.is_active(999, LeaseRule::Hlc));
        assert!(!c.is_active(1000, LeaseRule::Hlc));
        assert!(!c.is_active(400, LeaseRule::LocalBounded));
        assert!(c.is_active(399, LeaseRule::LocalBounded));
        let late = ClaimInfo {
            local_expires_ms: Some(5000),
            ..c
        };
        assert_eq!(late.until_ms(LeaseRule::LocalBounded), 1000);
    }
}
