//! Folded state: storing and reading tickets and the project, stale marks, refold and rebuild.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use matyan_core::canonical;
use matyan_core::query::ask_order;
use matyan_core::state::{Answer, Candidate, FieldValue};
use matyan_core::{
    Ask, ChangeRecord, Conflict, ConflictKind, OpId, ProjectState, ReplicaId, TicketId,
    TicketState,
};
use rusqlite::{OptionalExtension, Row, params};
use serde_json::Value;

use crate::category::StatusCategories;
use crate::changes::{IngestItem, Ingested, hlc_from};
use crate::db::{Index, from_sql_int, sql_int};
use crate::error::{Result, bad};

/// What [`Index::put_ticket`] changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PutTicket {
    /// False if the stored state was already identical (nothing was written).
    pub changed: bool,
    /// Conflicts that were not stored for this ticket before.
    pub new_conflicts: Vec<String>,
    /// Conflicts that were open before and are resolved now.
    pub resolved_conflicts: Vec<String>,
}

/// Tickets (and the project) whose changes were ingested but whose state was not stored yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stale {
    pub tickets: BTreeSet<TicketId>,
    pub project: bool,
}

impl Stale {
    pub fn is_empty(&self) -> bool {
        self.tickets.is_empty() && !self.project
    }
}

/// What a refold stored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Refolded {
    /// Every ticket that was refolded.
    pub tickets: Vec<TicketId>,
    /// The refolded tickets whose state changed.
    pub changed: Vec<TicketId>,
    /// Whether the project state was refolded.
    pub project: bool,
    /// Whether the project state changed.
    pub project_changed: bool,
    /// Conflicts found by this refold that were not stored before.
    pub new_conflicts: Vec<String>,
    /// Conflicts that this refold found resolved.
    pub resolved_conflicts: Vec<String>,
}

/// The result of [`Index::ingest_and_refold`] and [`Index::rebuild`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Refresh {
    pub ingested: Ingested,
    pub refolded: Refolded,
}

/// A ticket's state as canonical JSON.
fn state_json(state: &TicketState) -> Result<String> {
    let value = serde_json::to_value(state)?;
    let bytes = canonical::to_canonical(&value).or_else(|_| serde_json::to_vec(&value))?;
    String::from_utf8(bytes).map_err(bad)
}

/// `serde` reads a candidate's `"value": null` back as `None`. A `field` candidate always
/// carries its value (format.md 8.7), so `None` there means `null`.
pub(crate) fn fix_candidates(kind: ConflictKind, candidates: &mut [Candidate]) {
    if kind == ConflictKind::Field {
        for c in candidates.iter_mut().filter(|c| c.value.is_none()) {
            c.value = Some(Value::Null);
        }
    }
}

pub(crate) fn parse_state(text: &str) -> Result<TicketState> {
    let mut state: TicketState = serde_json::from_str(text)?;
    for c in &mut state.conflicts {
        fix_candidates(c.kind, &mut c.candidates);
    }
    Ok(state)
}

pub(crate) fn parse_kind(s: &str) -> Result<ConflictKind> {
    serde_json::from_value(Value::String(s.to_string())).map_err(bad)
}

pub(crate) fn parse_op(s: &str) -> Result<OpId> {
    s.parse().map_err(bad)
}

/// Reads a conflict row: `id, ticket, kind, field, candidates, result_op, resolved_by`.
pub(crate) fn conflict_from_row(r: &Row<'_>) -> Result<Conflict> {
    let kind = parse_kind(&r.get::<_, String>(2)?)?;
    let mut candidates: Vec<Candidate> = serde_json::from_str(&r.get::<_, String>(4)?)?;
    fix_candidates(kind, &mut candidates);
    Ok(Conflict {
        id: r.get(0)?,
        ticket: TicketId::parse(&r.get::<_, String>(1)?).map_err(bad)?,
        kind,
        field: r.get(3)?,
        candidates,
        result: r
            .get::<_, Option<String>>(5)?
            .as_deref()
            .map(parse_op)
            .transpose()?,
        resolved_by: r
            .get::<_, Option<String>>(6)?
            .as_deref()
            .map(parse_op)
            .transpose()?,
    })
}

impl Index {
    // ----- tickets -------------------------------------------------------------------------

    /// Stores a ticket's folded state: the full state as canonical JSON, the queryable columns,
    /// the set, note and conflict rows, and the search text. Clears the ticket's stale mark.
    ///
    /// Call it after the changes it was folded from are ingested: `updated_by` and the claim's
    /// `ingested_ms` are read from them. If the stored state is identical, nothing is written
    /// and the ticket's `seq` stays. Otherwise the row gets the transaction's `seq`, and each
    /// conflict keeps the `seq` that first found it.
    pub fn put_ticket(&self, state: &TicketState) -> Result<PutTicket> {
        self.write(|ix| {
            let categories = ix.status_categories()?;
            ix.put_ticket_with(state, &categories)
        })
    }

    pub(crate) fn put_ticket_with(
        &self,
        state: &TicketState,
        categories: &StatusCategories,
    ) -> Result<PutTicket> {
        let id = state.id.as_str();
        self.conn
            .prepare_cached("DELETE FROM stale_tickets WHERE ticket = ?1")?
            .execute([id])?;
        let json = state_json(state)?;
        let old: Option<String> = self
            .conn
            .prepare_cached("SELECT state FROM tickets WHERE id = ?1")?
            .query_row([id], |r| r.get(0))
            .optional()?;
        if old.as_deref() == Some(json.as_str()) {
            return Ok(PutTicket::default());
        }
        let seq = sql_int(self.txn_seq()?);

        let updated_by: Option<String> = self
            .conn
            .prepare_cached(
                "SELECT actor_id FROM changes \
                 WHERE id IN (SELECT change_id FROM ops WHERE ticket = ?1) \
                 ORDER BY hlc_wall DESC, hlc_counter DESC, replica DESC, id DESC LIMIT 1",
            )?
            .query_row([id], |r| r.get(0))
            .optional()?;

        // The claim's lease measured on the local clock from when this replica first stored
        // the claiming change (ARCHITECTURE.md, Unresolved item 4).
        let mut holder_ingested_ms: Option<i64> = None;
        let mut holder_local_expires_ms: Option<i64> = None;
        if let Some(claim) = &state.claim {
            let row: Option<(i64, i64)> = self
                .conn
                .prepare_cached("SELECT ingested_ms, hlc_wall FROM changes WHERE id = ?1")?
                .query_row([claim.last_change.as_str()], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            if let Some((ingested, wall)) = row {
                let lease = sql_int(claim.expires_ms).saturating_sub(wall).max(0);
                holder_ingested_ms = Some(ingested);
                holder_local_expires_ms = Some(ingested.saturating_add(lease));
            }
        }

        let labels = serde_json::to_string(&state.labels().collect::<Vec<_>>())?;
        let deps = serde_json::to_string(&state.deps().collect::<Vec<_>>())?;
        let created = state.created.as_ref();
        let claim = state.claim.as_ref();
        let rid: i64 = self
            .conn
            .prepare_cached(
                r#"INSERT INTO tickets (id, "exists", deleted, title, status, category, priority,
                    assignee, type, created_wall, created_counter, created_by, created_op,
                    updated_wall, updated_counter, updated_by, desc_head, holder, holder_op,
                    holder_since_wall, holder_since_counter, holder_change, lease_expires_ms,
                    holder_ingested_ms, holder_local_expires_ms, labels, deps, open_conflicts,
                    state, seq)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                    ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30)
                ON CONFLICT (id) DO UPDATE SET
                    "exists" = excluded."exists", deleted = excluded.deleted,
                    title = excluded.title, status = excluded.status,
                    category = excluded.category, priority = excluded.priority,
                    assignee = excluded.assignee, type = excluded.type,
                    created_wall = excluded.created_wall,
                    created_counter = excluded.created_counter,
                    created_by = excluded.created_by, created_op = excluded.created_op,
                    updated_wall = excluded.updated_wall,
                    updated_counter = excluded.updated_counter,
                    updated_by = excluded.updated_by, desc_head = excluded.desc_head,
                    holder = excluded.holder, holder_op = excluded.holder_op,
                    holder_since_wall = excluded.holder_since_wall,
                    holder_since_counter = excluded.holder_since_counter,
                    holder_change = excluded.holder_change,
                    lease_expires_ms = excluded.lease_expires_ms,
                    holder_ingested_ms = excluded.holder_ingested_ms,
                    holder_local_expires_ms = excluded.holder_local_expires_ms,
                    labels = excluded.labels, deps = excluded.deps,
                    open_conflicts = excluded.open_conflicts, state = excluded.state,
                    seq = excluded.seq
                RETURNING rid"#,
            )?
            .query_row(
                params![
                    id,
                    state.exists,
                    state.deleted(),
                    state.title(),
                    state.status(),
                    categories.category(state.status()).as_str(),
                    state.priority(),
                    state.assignee(),
                    state.ticket_type(),
                    created.map(|c| sql_int(c.hlc.wall_ms)),
                    created.map(|c| i64::from(c.hlc.counter)),
                    created.map(|c| c.actor.as_str()),
                    created.map(|c| c.op.to_string()),
                    state.updated.map(|h| sql_int(h.wall_ms)),
                    state.updated.map(|h| i64::from(h.counter)),
                    updated_by,
                    state.description.head.as_ref().map(|h| h.as_str()),
                    claim.map(|c| c.holder.as_str()),
                    claim.map(|c| c.op.to_string()),
                    claim.map(|c| sql_int(c.since.wall_ms)),
                    claim.map(|c| i64::from(c.since.counter)),
                    claim.map(|c| c.last_change.as_str()),
                    claim.map(|c| sql_int(c.expires_ms)),
                    holder_ingested_ms,
                    holder_local_expires_ms,
                    labels,
                    deps,
                    sql_int(state.open_conflicts().count() as u64),
                    json,
                    seq,
                ],
                |r| r.get(0),
            )?;

        self.conn
            .prepare_cached("DELETE FROM ticket_sets WHERE ticket = ?1")?
            .execute([id])?;
        let mut insert_set = self.conn.prepare_cached(
            "INSERT OR IGNORE INTO ticket_sets (ticket, field, value) VALUES (?1, ?2, ?3)",
        )?;
        for (field, values) in &state.sets {
            for value in values {
                insert_set.execute(params![id, field, value])?;
            }
        }

        self.conn
            .prepare_cached("DELETE FROM notes WHERE ticket = ?1")?
            .execute([id])?;
        let mut insert_note = self.conn.prepare_cached(
            "INSERT INTO notes (ticket, ord, op_id, hlc_wall, hlc_counter, actor_id, kind, body) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?;
        for (ord, note) in state.notes.iter().enumerate() {
            insert_note.execute(params![
                id,
                sql_int(ord as u64),
                note.id,
                sql_int(note.hlc.wall_ms),
                i64::from(note.hlc.counter),
                note.actor,
                note.kind,
                note.body,
            ])?;
        }

        let old_conflicts: HashMap<String, (i64, bool)> = self
            .conn
            .prepare_cached(
                "SELECT id, seq, resolved_by IS NOT NULL FROM conflicts WHERE ticket = ?1",
            )?
            .query_map([id], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
            .collect::<rusqlite::Result<_>>()?;
        self.conn
            .prepare_cached("DELETE FROM conflicts WHERE ticket = ?1")?
            .execute([id])?;
        let mut insert_conflict = self.conn.prepare_cached(
            "INSERT INTO conflicts (id, ticket, ord, kind, field, candidates, result_op, \
             resolved_by, seq) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )?;
        let mut out = PutTicket {
            changed: true,
            ..PutTicket::default()
        };
        for (ord, c) in state.conflicts.iter().enumerate() {
            let old = old_conflicts.get(&c.id);
            insert_conflict.execute(params![
                c.id,
                id,
                sql_int(ord as u64),
                c.kind.as_str(),
                c.field,
                serde_json::to_string(&c.candidates)?,
                c.result.as_ref().map(OpId::to_string),
                c.resolved_by.as_ref().map(OpId::to_string),
                old.map_or(seq, |o| o.0),
            ])?;
            match old {
                None if !out.new_conflicts.contains(&c.id) => out.new_conflicts.push(c.id.clone()),
                Some((_, false)) if c.is_resolved() => out.resolved_conflicts.push(c.id.clone()),
                _ => {}
            }
        }

        let mut body = state.description.text.clone();
        for note in &state.notes {
            body.push('\n');
            body.push_str(&note.body);
        }
        let label_text = state.labels().collect::<Vec<_>>().join(" ");
        if !label_text.is_empty() {
            body.push('\n');
            body.push_str(&label_text);
        }
        self.conn
            .prepare_cached("DELETE FROM search WHERE rowid = ?1")?
            .execute([rid])?;
        self.conn
            .prepare_cached(
                "INSERT INTO search (rowid, ticket, title, body) VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![rid, id, state.title(), body])?;
        Ok(out)
    }

    /// A ticket's full folded state, as stored by [`Index::put_ticket`].
    pub fn get_ticket(&self, id: &TicketId) -> Result<Option<TicketState>> {
        let text: Option<String> = self
            .conn
            .prepare_cached("SELECT state FROM tickets WHERE id = ?1")?
            .query_row([id.as_str()], |r| r.get(0))
            .optional()?;
        text.as_deref().map(parse_state).transpose()
    }

    /// Every stored ticket ID, sorted.
    pub fn ticket_ids(&self) -> Result<Vec<TicketId>> {
        self.conn
            .prepare_cached("SELECT id FROM tickets ORDER BY id")?
            .query_and_then([], |r| -> Result<TicketId> {
                TicketId::parse(&r.get::<_, String>(0)?).map_err(bad)
            })?
            .collect()
    }

    /// Tickets whose row changed after `seq` (views regeneration, claim-loss notices; runtime.md
    /// sections 14 and 15). Includes deleted and uncreated tickets.
    pub fn tickets_changed_since(&self, seq: u64) -> Result<Vec<TicketId>> {
        self.conn
            .prepare_cached("SELECT id FROM tickets WHERE seq > ?1 ORDER BY id")?
            .query_and_then([sql_int(seq)], |r| -> Result<TicketId> {
                TicketId::parse(&r.get::<_, String>(0)?).map_err(bad)
            })?
            .collect()
    }

    // ----- project -------------------------------------------------------------------------

    /// Stores the project state (`config` and `asks` rows) and clears the project's stale mark.
    /// Returns whether it changed. When the `statuses` setting changes, every ticket's
    /// `category` is computed again.
    pub fn put_project(&self, project: &ProjectState) -> Result<bool> {
        self.write(|ix| {
            ix.set_meta("project_stale", "0")?;
            let old = ix.get_project()?;
            if old == *project {
                return Ok(false);
            }
            ix.txn_seq()?;
            ix.conn.execute("DELETE FROM config", [])?;
            let mut insert_config = ix.conn.prepare_cached(
                "INSERT INTO config (key, value, op_id, hlc_wall, hlc_counter, actor_id) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (key, f) in &project.config {
                insert_config.execute(params![
                    key,
                    serde_json::to_string(&f.value)?,
                    f.op.to_string(),
                    sql_int(f.hlc.wall_ms),
                    i64::from(f.hlc.counter),
                    f.actor,
                ])?;
            }
            ix.conn.execute("DELETE FROM asks", [])?;
            let mut insert_ask = ix.conn.prepare_cached(
                "INSERT INTO asks (op_id, question, options, ticket, actor_id, hlc_wall, \
                 hlc_counter, answer, answer_op, answer_actor, answer_wall, answer_counter, \
                 replica) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            )?;
            for ask in project.asks.values() {
                let a = ask.answer.as_ref();
                insert_ask.execute(params![
                    ask.id.to_string(),
                    ask.question,
                    serde_json::to_string(&ask.options)?,
                    ask.ticket.as_ref().map(TicketId::as_str),
                    ask.actor,
                    sql_int(ask.hlc.wall_ms),
                    i64::from(ask.hlc.counter),
                    a.map(|a| a.text.as_str()),
                    a.map(|a| a.op.to_string()),
                    a.map(|a| a.actor.as_str()),
                    a.map(|a| sql_int(a.hlc.wall_ms)),
                    a.map(|a| i64::from(a.hlc.counter)),
                    ask.replica.as_ref().map(|r| r.as_str()),
                ])?;
            }
            if old.config("statuses") != project.config("statuses")
                || old.config("default_status") != project.config("default_status")
            {
                ix.recategorize(&StatusCategories::from_settings(
                    project.config("statuses"),
                    project.config("default_status"),
                ))?;
            }
            Ok(true)
        })
    }

    /// Computes every ticket's `category` again. A row whose category changes gets the
    /// transaction's `seq`, so `changed_since` and [`Index::tickets_changed_since`] see it.
    fn recategorize(&self, categories: &StatusCategories) -> Result<()> {
        let rows: Vec<(String, Option<String>, String)> = self
            .conn
            .prepare("SELECT id, status, category FROM tickets")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut update = self
            .conn
            .prepare_cached("UPDATE tickets SET category = ?2, seq = ?3 WHERE id = ?1")?;
        for (id, status, category) in rows {
            let new = categories.category(status.as_deref());
            if new.as_str() != category {
                let seq = sql_int(self.txn_seq()?);
                update.execute(params![id, new.as_str(), seq])?;
            }
        }
        Ok(())
    }

    /// The project state as stored by [`Index::put_project`] (the default state if none was).
    pub fn get_project(&self) -> Result<ProjectState> {
        self.read(|ix| {
            let config: BTreeMap<String, FieldValue> = ix
                .conn
                .prepare_cached(
                    "SELECT key, value, op_id, hlc_wall, hlc_counter, actor_id FROM config",
                )?
                .query_and_then([], |r| -> Result<(String, FieldValue)> {
                    Ok((
                        r.get(0)?,
                        FieldValue {
                            value: serde_json::from_str(&r.get::<_, String>(1)?)?,
                            op: parse_op(&r.get::<_, String>(2)?)?,
                            hlc: hlc_from(r.get(3)?, r.get(4)?),
                            actor: r.get(5)?,
                        },
                    ))
                })?
                .collect::<Result<_>>()?;
            let asks = ix
                .asks(false)?
                .into_iter()
                .map(|a| (a.id.clone(), a))
                .collect();
            Ok(ProjectState { config, asks })
        })
    }

    /// The asks, in the total order of format.md section 6 (`query::ask_order`: HLC, replica,
    /// change ID, numeric op index); only the unanswered ones if `unanswered_only`. The order is
    /// applied here rather than in SQL, where op IDs would sort as text (`/10` before `/2`).
    pub fn asks(&self, unanswered_only: bool) -> Result<Vec<Ask>> {
        let mut asks: Vec<Ask> = self
            .conn
            .prepare_cached(
                "SELECT op_id, question, options, ticket, actor_id, hlc_wall, hlc_counter, \
                 answer, answer_op, answer_actor, answer_wall, answer_counter, replica FROM asks \
                 WHERE (?1 = 0 OR answer_op IS NULL)",
            )?
            .query_and_then([unanswered_only], |r| -> Result<Ask> {
                let answer = match r.get::<_, Option<String>>(8)? {
                    Some(op) => Some(Answer {
                        op: parse_op(&op)?,
                        hlc: hlc_from(
                            r.get::<_, Option<i64>>(10)?.unwrap_or(0),
                            r.get::<_, Option<i64>>(11)?.unwrap_or(0),
                        ),
                        actor: r.get::<_, Option<String>>(9)?.unwrap_or_default(),
                        text: r.get::<_, Option<String>>(7)?.unwrap_or_default(),
                    }),
                    None => None,
                };
                Ok(Ask {
                    id: parse_op(&r.get::<_, String>(0)?)?,
                    question: r.get(1)?,
                    options: serde_json::from_str(&r.get::<_, String>(2)?)?,
                    ticket: r
                        .get::<_, Option<String>>(3)?
                        .map(|t| TicketId::parse(&t).map_err(bad))
                        .transpose()?,
                    actor: r.get(4)?,
                    hlc: hlc_from(r.get(5)?, r.get(6)?),
                    replica: r
                        .get::<_, Option<String>>(12)?
                        .map(|s| ReplicaId::parse(&s).map_err(bad))
                        .transpose()?,
                    answer,
                })
            })?
            .collect::<Result<_>>()?;
        asks.sort_by(|a, b| ask_order(a).cmp(&ask_order(b)));
        Ok(asks)
    }

    /// The status-to-category map from the stored `statuses` and `default_status` settings.
    pub fn status_categories(&self) -> Result<StatusCategories> {
        let setting = |key: &str| -> Result<Option<Value>> {
            let text: Option<String> = self
                .conn
                .prepare_cached("SELECT value FROM config WHERE key = ?1")?
                .query_row([key], |r| r.get(0))
                .optional()?;
            Ok(text
                .as_deref()
                .map(serde_json::from_str::<Value>)
                .transpose()?)
        };
        let statuses = setting("statuses")?;
        let default_status = setting("default_status")?;
        Ok(StatusCategories::from_settings(
            statuses.as_ref(),
            default_status.as_ref(),
        ))
    }

    // ----- stale marks, refold, rebuild ----------------------------------------------------

    /// The tickets (and whether the project) whose ingested changes are not folded into the
    /// stored state yet. Empty after every [`Index::ingest_and_refold`].
    pub fn stale(&self) -> Result<Stale> {
        self.read(|ix| {
            let tickets = ix
                .conn
                .prepare_cached("SELECT ticket FROM stale_tickets ORDER BY ticket")?
                .query_and_then([], |r| -> Result<TicketId> {
                    TicketId::parse(&r.get::<_, String>(0)?).map_err(bad)
                })?
                .collect::<Result<_>>()?;
            let project = ix.meta_value("project_stale")?.as_deref() == Some("1");
            Ok(Stale { tickets, project })
        })
    }

    /// Marks every ticket named by a stored op, and the project, stale, so the next
    /// [`Index::refold_stale`] refolds everything from the stored changes.
    pub fn mark_all_stale(&self) -> Result<()> {
        self.write(|ix| {
            ix.conn.execute(
                "INSERT OR IGNORE INTO stale_tickets (ticket) \
                 SELECT DISTINCT ticket FROM ops WHERE ticket IS NOT NULL",
                [],
            )?;
            ix.set_meta("project_stale", "1")
        })
    }

    /// Refolds every stale ticket and, if stale, the project, in one write transaction.
    ///
    /// `fold_ticket(id, changes)` gets every stored change that names the ticket, in total
    /// order, and returns its state (whose `id` must be `id`). `fold_project(changes)` gets every
    /// change with a project op, in total order. The project is refolded first, so ticket
    /// categories follow a new `statuses` setting.
    pub fn refold_stale<FT, FP>(
        &self,
        mut fold_ticket: FT,
        mut fold_project: FP,
    ) -> Result<Refolded>
    where
        FT: FnMut(&TicketId, &[ChangeRecord]) -> TicketState,
        FP: FnMut(&[ChangeRecord]) -> ProjectState,
    {
        self.write(|ix| {
            let stale = ix.stale()?;
            let mut out = Refolded::default();
            if stale.project {
                let changes = ix.project_changes()?;
                out.project = true;
                out.project_changed = ix.put_project(&fold_project(&changes))?;
            }
            let categories = ix.status_categories()?;
            for id in stale.tickets {
                let changes = ix.changes_for_ticket(&id)?;
                let state = fold_ticket(&id, &changes);
                if state.id != id {
                    return Err(bad(format!(
                        "the fold returned the state of {} for {id}",
                        state.id
                    )));
                }
                let put = ix.put_ticket_with(&state, &categories)?;
                if put.changed {
                    out.changed.push(id.clone());
                }
                out.new_conflicts.extend(put.new_conflicts);
                out.resolved_conflicts.extend(put.resolved_conflicts);
                out.tickets.push(id);
            }
            Ok(out)
        })
    }

    /// The refresh's ingest step (runtime.md section 6, step 5) in one write transaction:
    /// stores the new changes, then refolds every stale ticket and the project if needed.
    pub fn ingest_and_refold<FT, FP>(
        &self,
        items: &[IngestItem],
        now_ms: u64,
        fold_ticket: FT,
        fold_project: FP,
    ) -> Result<Refresh>
    where
        FT: FnMut(&TicketId, &[ChangeRecord]) -> TicketState,
        FP: FnMut(&[ChangeRecord]) -> ProjectState,
    {
        self.write(|ix| {
            let ingested = ix.ingest(items, now_ms)?;
            let refolded = ix.refold_stale(fold_ticket, fold_project)?;
            Ok(Refresh { ingested, refolded })
        })
    }

    /// A full rebuild (runtime.md section 7) in one write transaction: drops and creates every
    /// table with a new epoch, ingests `items` (every valid change file) and folds every ticket
    /// and the project. Call it under the write lock. If anything fails, the transaction rolls
    /// back and the old index stays as it was.
    ///
    /// The binding, `seq` and each change's `ingested_ms` are carried over from the old index
    /// when it is readable; new changes get `now_ms`.
    ///
    /// The version is checked again inside the transaction: if another process rebuilt the file
    /// with a newer Matyan since this one looked, this fails with [`IndexError::NewerIndex`]
    /// and leaves the file alone (runtime.md section 7).
    ///
    /// [`IndexError::NewerIndex`]: crate::IndexError::NewerIndex
    pub fn rebuild<FT, FP>(
        &self,
        items: &[IngestItem],
        now_ms: u64,
        fold_ticket: FT,
        fold_project: FP,
    ) -> Result<Refresh>
    where
        FT: FnMut(&TicketId, &[ChangeRecord]) -> TicketState,
        FP: FnMut(&[ChangeRecord]) -> ProjectState,
    {
        self.write(|ix| {
            // Refuse an index a newer Matyan built while this process waited for the lock.
            ix.status()?;
            let kept = ix.ingest_times().unwrap_or_default();
            ix.reset_schema()?;
            let ingested = ix.ingest_with(items, &|id| {
                kept.get(id.as_str()).copied().unwrap_or(now_ms)
            })?;
            ix.set_meta("project_stale", "1")?;
            let refolded = ix.refold_stale(fold_ticket, fold_project)?;
            Ok(Refresh { ingested, refolded })
        })
    }

    /// One stored conflict by ID.
    pub fn conflict(&self, id: &str) -> Result<Option<Conflict>> {
        self.conn
            .prepare_cached(
                "SELECT id, ticket, kind, field, candidates, result_op, resolved_by \
                 FROM conflicts WHERE id = ?1 ORDER BY ticket, ord LIMIT 1",
            )?
            .query_and_then([id], conflict_from_row)?
            .next()
            .transpose()
    }

    /// The local `ingested_ms` of a stored change.
    pub fn ingested_ms(&self, id: &matyan_core::ChangeId) -> Result<Option<u64>> {
        Ok(self
            .conn
            .prepare_cached("SELECT ingested_ms FROM changes WHERE id = ?1")?
            .query_row([id.as_str()], |r| r.get::<_, i64>(0))
            .optional()?
            .map(from_sql_int))
    }
}
