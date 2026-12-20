//! Raw changes: ingest, reads in total order, the replicas table and `seen` vectors, and the
//! file bookkeeping of the refresh (`dirs`, `rejected`, `committed`, `mtime_ns`).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use matyan_core::canonical;
use matyan_core::validate;
use matyan_core::{ActorKind, ChangeId, ChangeRecord, Hlc, Op, ReplicaId, TicketId};
use rusqlite::{OptionalExtension, Row, params};
use serde_json::Value;

use crate::db::{Index, from_sql_int, sql_int};
use crate::error::{IndexError, Result, bad};

/// One change to ingest: a validated record plus what the index keeps about its file.
#[derive(Debug, Clone, PartialEq)]
pub struct IngestItem {
    pub record: ChangeRecord,
    /// The file's path as the engine lists it (runtime.md section 7: relative to the data
    /// dir, with `/`). Unique per change. [`IngestItem::new`] uses the project-relative path
    /// `ops/<YYYY-MM>/<name>` of format.md section 3.
    pub path: String,
    /// The file's modification time in nanoseconds since the Unix epoch, if known (the S2 stat
    /// sweep compares it).
    pub mtime_ns: Option<i64>,
    /// Whether the file is already in a git commit (`false` for a change just written).
    pub committed: bool,
}

impl IngestItem {
    /// An item at the record's project-relative path, not committed, with no mtime.
    pub fn new(record: ChangeRecord) -> Self {
        let path = validate::relative_path(&record);
        IngestItem {
            record,
            path,
            mtime_ns: None,
            committed: false,
        }
    }

    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = path.into();
        self
    }

    pub fn with_mtime_ns(mut self, mtime_ns: i64) -> Self {
        self.mtime_ns = Some(mtime_ns);
        self
    }

    pub fn with_committed(mut self, committed: bool) -> Self {
        self.committed = committed;
        self
    }
}

/// What an ingest stored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ingested {
    /// The `seq` of the write transaction, if anything new was stored.
    pub seq: Option<u64>,
    /// The changes stored now, in input order.
    pub inserted: Vec<ChangeId>,
    /// Items whose change was already stored (or appeared twice in the batch): no-ops.
    pub skipped: usize,
    /// Tickets named by a ticket op of a new change: they must be refolded.
    pub tickets: BTreeSet<TicketId>,
    /// Whether a new change holds a project op: the project state must be refolded.
    pub project: bool,
}

impl Ingested {
    /// True if nothing new was stored.
    pub fn is_empty(&self) -> bool {
        self.inserted.is_empty()
    }
}

/// What the index keeps about a change's file (no bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeFile {
    pub id: ChangeId,
    pub path: String,
    pub hlc: Hlc,
    pub replica: ReplicaId,
    pub actor_id: String,
    /// The file's size in bytes.
    pub size: u64,
    pub mtime_ns: Option<i64>,
    pub committed: bool,
    /// The local time this replica first stored the change.
    pub ingested_ms: u64,
    /// The `seq` of the ingest that stored it.
    pub seq: u64,
}

/// A row of the `replicas` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplicaInfo {
    pub replica: ReplicaId,
    /// The greatest HLC among this replica's stored changes.
    pub max_hlc: Hlc,
    /// How many of its changes are stored.
    pub count: u64,
}

/// A row of the `dirs` table (runtime.md section 6, step 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub path: String,
    pub mtime_ns: i64,
    pub listed_at_ms: u64,
}

/// A row of the `rejected` table: an invalid file that blocks the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected {
    pub path: String,
    pub reason: String,
    pub checked_at_ms: u64,
}

const FILE_COLS: &str = "id, path, hlc_wall, hlc_counter, replica, actor_id, size, mtime_ns, \
                         committed, ingested_ms, seq";

fn file_from_row(r: &Row<'_>) -> Result<ChangeFile> {
    Ok(ChangeFile {
        id: ChangeId::parse(&r.get::<_, String>(0)?).map_err(bad)?,
        path: r.get(1)?,
        hlc: hlc_from(r.get(2)?, r.get(3)?),
        replica: ReplicaId::parse(&r.get::<_, String>(4)?).map_err(bad)?,
        actor_id: r.get(5)?,
        size: from_sql_int(r.get(6)?),
        mtime_ns: r.get(7)?,
        committed: r.get(8)?,
        ingested_ms: from_sql_int(r.get(9)?),
        seq: from_sql_int(r.get(10)?),
    })
}

/// An HLC from its two stored integers.
pub(crate) fn hlc_from(wall: i64, counter: i64) -> Hlc {
    Hlc::new(
        from_sql_int(wall),
        u32::try_from(counter).unwrap_or(u32::MAX),
    )
}

/// Rebuilds a record from the stored file bytes (canonical JSON and a line feed).
pub(crate) fn decode_record(id: &str, bytes: &[u8]) -> Result<ChangeRecord> {
    let id = ChangeId::parse(id).map_err(bad)?;
    let body = bytes.strip_suffix(b"\n").ok_or_else(|| {
        bad(format!(
            "change {id}: stored bytes lack the final line feed"
        ))
    })?;
    let raw: Value = serde_json::from_slice(body)?;
    let change =
        validate::decode_change_value(&raw).map_err(|e| bad(format!("change {id}: {e}")))?;
    Ok(ChangeRecord { id, change, raw })
}

/// A JSON array of strings, for `IN (SELECT value FROM json_each(?))`.
pub(crate) fn json_list<I, S>(items: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let list: Vec<String> = items.into_iter().map(|s| s.as_ref().to_string()).collect();
    Ok(serde_json::to_string(&list)?)
}

impl Index {
    // ----- ingest --------------------------------------------------------------------------

    /// Stores new changes in one write transaction (or in the caller's [`Index::write`]):
    /// rows in `changes` and `ops`, the `replicas` maxima, and the stale marks of the touched
    /// tickets and of the project. A change already stored is skipped, so ingesting the same
    /// change twice is a no-op. `now_ms` is recorded as each new change's `ingested_ms`.
    ///
    /// The folded state is not updated here: refold the returned tickets and put their states
    /// in the same transaction (or use [`Index::ingest_and_refold`]).
    ///
    /// Each record must be a validated change (`decode_change_file` or `encode_valid`); its
    /// raw JSON must hash to its ID ([`IndexError::RecordMismatch`] otherwise).
    pub fn ingest(&self, items: &[IngestItem], now_ms: u64) -> Result<Ingested> {
        self.ingest_with(items, &|_| now_ms)
    }

    pub(crate) fn ingest_with(
        &self,
        items: &[IngestItem],
        ingested_ms: &dyn Fn(&ChangeId) -> u64,
    ) -> Result<Ingested> {
        self.write(|ix| {
            let mut out = Ingested::default();
            for item in items {
                if ix.ingest_one(item, ingested_ms(&item.record.id), &mut out)? {
                    out.inserted.push(item.record.id.clone());
                } else {
                    out.skipped += 1;
                }
            }
            if !out.inserted.is_empty() {
                out.seq = Some(ix.txn_seq()?);
            }
            Ok(out)
        })
    }

    fn ingest_one(&self, item: &IngestItem, ingested_ms: u64, out: &mut Ingested) -> Result<bool> {
        let record = &item.record;
        let change = &record.change;
        if self.contains_change(&record.id)? {
            return Ok(false);
        }
        let canonical_bytes = canonical::to_canonical(&record.raw)
            .map_err(|e| bad(format!("change {}: {e}", record.id)))?;
        if canonical::change_id(&canonical_bytes) != record.id {
            return Err(IndexError::RecordMismatch(record.id.clone()));
        }
        let raw_ops = record
            .raw
            .get("ops")
            .and_then(Value::as_array)
            .filter(|ops| ops.len() == change.ops.len())
            .ok_or_else(|| bad(format!("change {}: raw ops do not match", record.id)))?;
        let seq = self.txn_seq()?;
        let has_project_ops = change.ops.iter().any(|op| op.ticket().is_none());
        let mut bytes = canonical_bytes;
        bytes.push(b'\n');
        let actor_kind = match change.actor.kind {
            ActorKind::Human => "human",
            ActorKind::Agent => "agent",
        };
        self.conn
            .prepare_cached(
                "INSERT INTO changes (id, path, hlc_wall, hlc_counter, replica, actor_id, \
                 actor_kind, v, seen, bytes, size, mtime_ns, committed, has_project_ops, \
                 ingested_ms, seq) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            )?
            .execute(params![
                record.id.as_str(),
                item.path,
                sql_int(change.hlc.wall_ms),
                i64::from(change.hlc.counter),
                change.replica.as_str(),
                change.actor.id(),
                actor_kind,
                i64::from(change.v),
                serde_json::to_string(&change.seen)?,
                bytes,
                sql_int(bytes.len() as u64),
                item.mtime_ns,
                item.committed,
                has_project_ops,
                sql_int(ingested_ms),
                sql_int(seq),
            ])?;

        let mut insert_op = self.conn.prepare_cached(
            "INSERT INTO ops (change_id, idx, t, ticket, field, op) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        let mut mark_stale = self
            .conn
            .prepare_cached("INSERT OR IGNORE INTO stale_tickets (ticket) VALUES (?1)")?;
        for (idx, (op, raw_op)) in change.ops.iter().zip(raw_ops).enumerate() {
            let field = match op {
                Op::Set { field, .. } | Op::Add { field, .. } | Op::Remove { field, .. } => {
                    Some(field.as_str())
                }
                Op::Config { key, .. } => Some(key.as_str()),
                _ => None,
            };
            let op_json = String::from_utf8(
                canonical::to_canonical(raw_op).map_err(|e| bad(format!("op {idx}: {e}")))?,
            )
            .map_err(bad)?;
            let ticket = op.ticket();
            insert_op.execute(params![
                record.id.as_str(),
                sql_int(idx as u64),
                op.type_name(),
                ticket.map(TicketId::as_str),
                field,
                op_json,
            ])?;
            if let Some(t) = ticket
                && out.tickets.insert(t.clone())
            {
                mark_stale.execute([t.as_str()])?;
            }
        }

        self.conn
            .prepare_cached(
                "INSERT INTO replicas (replica, max_wall, max_counter, count) \
                 VALUES (?1, ?2, ?3, 1) \
                 ON CONFLICT (replica) DO UPDATE SET \
                   count = count + 1, \
                   max_wall = CASE WHEN (excluded.max_wall, excluded.max_counter) \
                       > (max_wall, max_counter) THEN excluded.max_wall ELSE max_wall END, \
                   max_counter = CASE WHEN (excluded.max_wall, excluded.max_counter) \
                       > (max_wall, max_counter) THEN excluded.max_counter ELSE max_counter END",
            )?
            .execute(params![
                change.replica.as_str(),
                sql_int(change.hlc.wall_ms),
                i64::from(change.hlc.counter),
            ])?;

        if has_project_ops {
            self.set_meta("project_stale", "1")?;
            out.project = true;
        }
        Ok(true)
    }

    // ----- reading changes -----------------------------------------------------------------

    /// Every stored change ID.
    pub fn known_change_ids(&self) -> Result<HashSet<ChangeId>> {
        let mut stmt = self.conn.prepare_cached("SELECT id FROM changes")?;
        let ids = stmt
            .query_and_then([], |r| -> Result<ChangeId> {
                ChangeId::parse(&r.get::<_, String>(0)?).map_err(bad)
            })?
            .collect::<Result<HashSet<_>>>()?;
        Ok(ids)
    }

    /// Every stored change's path (runtime.md section 6, step 3: known names are skipped).
    pub fn known_paths(&self) -> Result<HashSet<String>> {
        let mut stmt = self.conn.prepare_cached("SELECT path FROM changes")?;
        let paths = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<HashSet<String>>>()?;
        Ok(paths)
    }

    /// The stored paths under the given directories (`ops/2026-12` holds `ops/2026-12/...`),
    /// for a refresh that lists only those directories: a range scan of the `path` index, so the
    /// cost follows the directories' size, not the project's.
    pub fn known_paths_in<'a, I>(&self, dirs: I) -> Result<HashSet<String>>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT path FROM changes WHERE path >= ?1 AND path < ?2")?;
        let mut paths = HashSet::new();
        for dir in dirs {
            let dir = dir.trim_end_matches('/');
            // Every path that starts with `<dir>/`: `0` is the byte after `/`.
            let rows = stmt.query_map(params![format!("{dir}/"), format!("{dir}0")], |r| {
                r.get::<_, String>(0)
            })?;
            for p in rows {
                paths.insert(p?);
            }
        }
        Ok(paths)
    }

    /// Whether a change is stored.
    pub fn contains_change(&self, id: &ChangeId) -> Result<bool> {
        Ok(self
            .conn
            .prepare_cached("SELECT 1 FROM changes WHERE id = ?1")?
            .exists([id.as_str()])?)
    }

    /// The number of stored changes.
    pub fn change_count(&self) -> Result<u64> {
        let n: i64 = self
            .conn
            .query_row("SELECT count(*) FROM changes", [], |r| r.get(0))?;
        Ok(from_sql_int(n))
    }

    /// One stored change, rebuilt from its bytes.
    pub fn get_change(&self, id: &ChangeId) -> Result<Option<ChangeRecord>> {
        let row: Option<(String, Vec<u8>)> = self
            .conn
            .prepare_cached("SELECT id, bytes FROM changes WHERE id = ?1")?
            .query_row([id.as_str()], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        row.map(|(id, bytes)| decode_record(&id, &bytes))
            .transpose()
    }

    /// The exact bytes of a change's file, to restore a lost or damaged file.
    pub fn change_bytes(&self, id: &ChangeId) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .prepare_cached("SELECT bytes FROM changes WHERE id = ?1")?
            .query_row([id.as_str()], |r| r.get(0))
            .optional()?)
    }

    /// What the index keeps about one change's file.
    pub fn change_file(&self, id: &ChangeId) -> Result<Option<ChangeFile>> {
        let sql = format!("SELECT {FILE_COLS} FROM changes WHERE id = ?1");
        self.conn
            .prepare_cached(&sql)?
            .query_and_then([id.as_str()], file_from_row)?
            .next()
            .transpose()
    }

    /// Every stored change's file record, in total order (the S2 stat sweep).
    pub fn change_files(&self) -> Result<Vec<ChangeFile>> {
        let sql =
            format!("SELECT {FILE_COLS} FROM changes ORDER BY hlc_wall, hlc_counter, replica, id");
        self.conn
            .prepare_cached(&sql)?
            .query_and_then([], file_from_row)?
            .collect()
    }

    /// The changes not yet committed to git, in total order.
    pub fn pending_changes(&self) -> Result<Vec<ChangeFile>> {
        let sql = format!(
            "SELECT {FILE_COLS} FROM changes WHERE committed = 0 \
             ORDER BY hlc_wall, hlc_counter, replica, id"
        );
        self.conn
            .prepare_cached(&sql)?
            .query_and_then([], file_from_row)?
            .collect()
    }

    /// `SELECT count(*) FROM changes WHERE committed = 0` (runtime.md section 11).
    pub fn pending_count(&self) -> Result<u64> {
        let n: i64 = self.conn.query_row(
            "SELECT count(*) FROM changes WHERE committed = 0",
            [],
            |r| r.get(0),
        )?;
        Ok(from_sql_int(n))
    }

    /// Every change with an op on `ticket`, in the total order of format.md section 6 (HLC,
    /// then replica, then change ID). This is the fold's input for one ticket.
    pub fn changes_for_ticket(&self, ticket: &TicketId) -> Result<Vec<ChangeRecord>> {
        self.read(|ix| {
            ix.conn
                .prepare_cached(
                    "SELECT c.id, c.bytes FROM changes c \
                     WHERE c.id IN (SELECT o.change_id FROM ops o WHERE o.ticket = ?1) \
                     ORDER BY c.hlc_wall, c.hlc_counter, c.replica, c.id",
                )?
                .query_and_then([ticket.as_str()], |r| -> Result<ChangeRecord> {
                    decode_record(&r.get::<_, String>(0)?, &r.get::<_, Vec<u8>>(1)?)
                })?
                .collect()
        })
    }

    /// Every change that holds a project op (`ask`, `answer`, `config`), in total order: the
    /// project fold's input.
    pub fn project_changes(&self) -> Result<Vec<ChangeRecord>> {
        self.read(|ix| {
            ix.conn
                .prepare_cached(
                    "SELECT id, bytes FROM changes WHERE has_project_ops = 1 \
                     ORDER BY hlc_wall, hlc_counter, replica, id",
                )?
                .query_and_then([], |r| -> Result<ChangeRecord> {
                    decode_record(&r.get::<_, String>(0)?, &r.get::<_, Vec<u8>>(1)?)
                })?
                .collect()
        })
    }

    /// Every stored change, in total order. For tools and tests; a full refold should use
    /// [`Index::changes_for_ticket`] per ticket.
    pub fn all_changes(&self) -> Result<Vec<ChangeRecord>> {
        self.read(|ix| {
            ix.conn
                .prepare_cached(
                    "SELECT id, bytes FROM changes ORDER BY hlc_wall, hlc_counter, replica, id",
                )?
                .query_and_then([], |r| -> Result<ChangeRecord> {
                    decode_record(&r.get::<_, String>(0)?, &r.get::<_, Vec<u8>>(1)?)
                })?
                .collect()
        })
    }

    /// The tickets a stored change has ticket ops on.
    pub fn tickets_of_change(&self, id: &ChangeId) -> Result<BTreeSet<TicketId>> {
        self.conn
            .prepare_cached(
                "SELECT DISTINCT ticket FROM ops WHERE change_id = ?1 AND ticket IS NOT NULL",
            )?
            .query_and_then([id.as_str()], |r| -> Result<TicketId> {
                TicketId::parse(&r.get::<_, String>(0)?).map_err(bad)
            })?
            .collect()
    }

    // ----- replicas, HLC and seen ----------------------------------------------------------

    /// The greatest HLC of all stored changes, from any replica: `last` for HLC generation
    /// (format.md section 5).
    pub fn max_hlc(&self) -> Result<Option<Hlc>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT max_wall, max_counter FROM replicas \
                 ORDER BY max_wall DESC, max_counter DESC LIMIT 1",
            )?
            .query_row([], |r| Ok(hlc_from(r.get(0)?, r.get(1)?)))
            .optional()?)
    }

    /// The `replicas` table, by replica ID.
    pub fn replicas(&self) -> Result<Vec<ReplicaInfo>> {
        self.conn
            .prepare_cached(
                "SELECT replica, max_wall, max_counter, count FROM replicas ORDER BY replica",
            )?
            .query_and_then([], |r| -> Result<ReplicaInfo> {
                Ok(ReplicaInfo {
                    replica: ReplicaId::parse(&r.get::<_, String>(0)?).map_err(bad)?,
                    max_hlc: hlc_from(r.get(1)?, r.get(2)?),
                    count: from_sql_int(r.get(3)?),
                })
            })?
            .collect()
    }

    /// The bounded `seen` vector of format.md section 6 for a new change that touches
    /// `tickets`: every replica other than `own` that has at least one stored change with an op
    /// on one of these tickets, mapped to the greatest HLC among *all* of that replica's stored
    /// changes. Replicas that only touched other tickets are left out.
    pub fn seen_vector<'a, I>(
        &self,
        tickets: I,
        own: &ReplicaId,
    ) -> Result<BTreeMap<ReplicaId, Hlc>>
    where
        I: IntoIterator<Item = &'a TicketId>,
    {
        let list = json_list(tickets.into_iter().map(TicketId::as_str))?;
        self.conn
            .prepare_cached(
                "SELECT r.replica, r.max_wall, r.max_counter FROM replicas r \
                 WHERE r.replica <> ?2 AND r.replica IN ( \
                     SELECT c.replica FROM ops o JOIN changes c ON c.id = o.change_id \
                     WHERE o.ticket IN (SELECT value FROM json_each(?1)))",
            )?
            .query_and_then(params![list, own.as_str()], replica_max)?
            .collect()
    }

    /// The unbounded `seen` vector: every replica other than `own` with its greatest HLC
    /// (runtime.md section 5, step 6; format.md allows the extra entries).
    pub fn seen_all(&self, own: &ReplicaId) -> Result<BTreeMap<ReplicaId, Hlc>> {
        self.conn
            .prepare_cached(
                "SELECT replica, max_wall, max_counter FROM replicas WHERE replica <> ?1",
            )?
            .query_and_then([own.as_str()], replica_max)?
            .collect()
    }

    // ----- file bookkeeping ----------------------------------------------------------------

    /// Sets the `committed` flag of these changes. Returns how many rows changed.
    pub fn set_committed<'a, I>(&self, ids: I, committed: bool) -> Result<usize>
    where
        I: IntoIterator<Item = &'a ChangeId>,
    {
        let list = json_list(ids.into_iter().map(ChangeId::as_str))?;
        self.write(|ix| {
            Ok(ix.conn.execute(
                "UPDATE changes SET committed = ?2 \
                 WHERE id IN (SELECT value FROM json_each(?1)) AND committed <> ?2",
                params![list, committed],
            )?)
        })
    }

    /// Sets the `committed` flag of the changes at these paths. Returns how many rows changed.
    pub fn set_committed_paths<I, S>(&self, paths: I, committed: bool) -> Result<usize>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let list = json_list(paths)?;
        self.write(|ix| {
            Ok(ix.conn.execute(
                "UPDATE changes SET committed = ?2 \
                 WHERE path IN (SELECT value FROM json_each(?1)) AND committed <> ?2",
                params![list, committed],
            )?)
        })
    }

    /// Records a file's mtime after it was restored or touched. Returns false if no change has
    /// this path.
    pub fn set_mtime_ns(&self, path: &str, mtime_ns: Option<i64>) -> Result<bool> {
        self.write(|ix| {
            Ok(ix.conn.execute(
                "UPDATE changes SET mtime_ns = ?2 WHERE path = ?1",
                params![path, mtime_ns],
            )? > 0)
        })
    }

    /// The `dirs` table, by path.
    pub fn dirs(&self) -> Result<Vec<DirEntry>> {
        self.conn
            .prepare_cached("SELECT path, mtime_ns, listed_at_ms FROM dirs ORDER BY path")?
            .query_and_then([], |r| -> Result<DirEntry> {
                Ok(DirEntry {
                    path: r.get(0)?,
                    mtime_ns: r.get(1)?,
                    listed_at_ms: from_sql_int(r.get(2)?),
                })
            })?
            .collect()
    }

    /// Inserts or replaces `dirs` rows.
    pub fn put_dirs(&self, dirs: &[DirEntry]) -> Result<()> {
        self.write(|ix| {
            let mut stmt = ix.conn.prepare_cached(
                "INSERT INTO dirs (path, mtime_ns, listed_at_ms) VALUES (?1, ?2, ?3) \
                 ON CONFLICT (path) DO UPDATE SET mtime_ns = excluded.mtime_ns, \
                 listed_at_ms = excluded.listed_at_ms",
            )?;
            for d in dirs {
                stmt.execute(params![d.path, d.mtime_ns, sql_int(d.listed_at_ms)])?;
            }
            Ok(())
        })
    }

    /// Removes a `dirs` row.
    pub fn remove_dir(&self, path: &str) -> Result<()> {
        self.write(|ix| {
            ix.conn
                .execute("DELETE FROM dirs WHERE path = ?1", [path])?;
            Ok(())
        })
    }

    /// The `rejected` table, by path. Non-empty means the project is blocked.
    pub fn rejected(&self) -> Result<Vec<Rejected>> {
        self.conn
            .prepare_cached("SELECT path, reason, checked_at_ms FROM rejected ORDER BY path")?
            .query_and_then([], |r| -> Result<Rejected> {
                Ok(Rejected {
                    path: r.get(0)?,
                    reason: r.get(1)?,
                    checked_at_ms: from_sql_int(r.get(2)?),
                })
            })?
            .collect()
    }

    /// Replaces the whole `rejected` table (rows are checked again on every refresh).
    pub fn replace_rejected(&self, rows: &[Rejected]) -> Result<()> {
        self.write(|ix| {
            ix.conn.execute("DELETE FROM rejected", [])?;
            let mut stmt = ix.conn.prepare_cached(
                "INSERT OR REPLACE INTO rejected (path, reason, checked_at_ms) VALUES (?1, ?2, ?3)",
            )?;
            for row in rows {
                stmt.execute(params![row.path, row.reason, sql_int(row.checked_at_ms)])?;
            }
            Ok(())
        })
    }

    /// The local `ingested_ms` of every stored change, for carrying over a rebuild. Errors on an
    /// index whose `changes` table has another shape.
    pub(crate) fn ingest_times(&self) -> Result<std::collections::HashMap<String, u64>> {
        let mut stmt = self.conn.prepare("SELECT id, ingested_ms FROM changes")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .map(|r| r.map(|(id, ms)| (id, from_sql_int(ms))))
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }
}

fn replica_max(r: &Row<'_>) -> Result<(ReplicaId, Hlc)> {
    Ok((
        ReplicaId::parse(&r.get::<_, String>(0)?).map_err(bad)?,
        hlc_from(r.get(1)?, r.get(2)?),
    ))
}
