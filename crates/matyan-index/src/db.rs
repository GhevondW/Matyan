//! Opening the index, its version and binding, transactions, rebuild and clear.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::{IndexError, Result};
use crate::schema::{DDL, SCHEMA_VERSION};

/// The index's file name inside the state dir (runtime.md section 2).
pub const INDEX_FILE_NAME: &str = "index.sqlite";

/// How long a statement waits for a lock held by another connection before failing with
/// `SQLITE_BUSY`.
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// The value written to `meta.engine` when the index is built.
pub const ENGINE: &str = concat!("matyan ", env!("CARGO_PKG_VERSION"));

/// The data tables, emptied by [`Index::clear`].
const DATA_TABLES: [&str; 13] = [
    "changes",
    "ops",
    "replicas",
    "tickets",
    "ticket_sets",
    "notes",
    "conflicts",
    "config",
    "asks",
    "search",
    "dirs",
    "rejected",
    "stale_tickets",
];

/// What [`Index::status`] found in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexStatus {
    /// Built by this schema and fold version: ready to use.
    Ready,
    /// A new, empty file: it must be built ([`Index::ensure_ready`]) and every change file
    /// ingested.
    Empty,
    /// Built by an older schema or fold version (or holding unknown tables): it must be
    /// rebuilt. Version 0 means "missing".
    Outdated {
        schema_version: i64,
        fold_version: i64,
    },
}

/// The `meta` table (runtime.md section 7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexMeta {
    pub schema_version: i64,
    pub fold_version: i64,
    /// The project ID this index belongs to; `None` until [`Index::bind`].
    pub project: Option<String>,
    /// The data location key this index belongs to (runtime.md section 13); `None` until
    /// [`Index::bind`].
    pub location: Option<String>,
    /// Random, new at each build, rebuild and [`Index::clear`].
    pub epoch: String,
    /// Bumped once by every write transaction that changes changes, tickets or the project.
    pub seq: u64,
    /// When the index was last built, in milliseconds since the Unix epoch.
    pub built_at_ms: u64,
    /// The Matyan version that built it.
    pub engine: String,
}

/// The two values other processes poll to notice a rebuild (`epoch`) or new data (`seq`)
/// (runtime.md section 6, step 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexVersion {
    pub epoch: String,
    pub seq: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tx {
    None,
    Read,
    Write,
}

/// The SQLite index of one project, on one connection.
///
/// See the crate documentation for the model. An `Index` is `Send` but not `Sync`: give each
/// thread its own (opening is cheap), or guard one with a mutex.
pub struct Index {
    pub(crate) conn: Connection,
    path: Option<PathBuf>,
    fold_version: i64,
    tx: Cell<Tx>,
    txn_seq: Cell<Option<u64>>,
}

impl std::fmt::Debug for Index {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Index")
            .field("path", &self.path)
            .field("fold_version", &self.fold_version)
            .finish_non_exhaustive()
    }
}

impl Index {
    /// Opens (or creates) the index file at `path` and sets the pragmas: WAL, `synchronous =
    /// NORMAL`, a 5 s busy timeout, foreign keys off.
    ///
    /// `fold_version` is the version of the fold code (see [`SCHEMA_VERSION`]); an index built
    /// with another fold version is [`IndexStatus::Outdated`].
    ///
    /// Opening never builds or rebuilds anything: check [`Index::status`], and call
    /// [`Index::ensure_ready`] under the project write lock when it is not `Ready`.
    ///
    /// Errors: [`IndexError::NewerIndex`] if a newer Matyan built the file (nothing is touched);
    /// [`IndexError::Corrupt`] if the file is not a database. The parent directory must exist.
    pub fn open(path: impl AsRef<Path>, fold_version: u32) -> Result<Index> {
        let path = path.as_ref();
        let conn = Connection::open(path)?;
        Self::setup(conn, Some(path.to_path_buf()), fold_version)
    }

    /// Opens `<state_dir>/index.sqlite`.
    pub fn open_in_state_dir(state_dir: impl AsRef<Path>, fold_version: u32) -> Result<Index> {
        Self::open(state_dir.as_ref().join(INDEX_FILE_NAME), fold_version)
    }

    /// A private in-memory index, for tests. It starts [`IndexStatus::Empty`].
    pub fn open_in_memory(fold_version: u32) -> Result<Index> {
        Self::setup(Connection::open_in_memory()?, None, fold_version)
    }

    fn setup(conn: Connection, path: Option<PathBuf>, fold_version: u32) -> Result<Index> {
        conn.busy_timeout(BUSY_TIMEOUT)?;
        let index = Index {
            conn,
            path,
            fold_version: i64::from(fold_version),
            tx: Cell::new(Tx::None),
            txn_seq: Cell::new(None),
        };
        // Refuse a newer index before changing anything in the file.
        index.status()?;
        let _mode: String = index
            .conn
            .query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        index.conn.pragma_update(None, "synchronous", "NORMAL")?;
        index.conn.pragma_update(None, "foreign_keys", "OFF")?;
        let fts5: bool =
            index
                .conn
                .query_row("SELECT sqlite_compileoption_used('ENABLE_FTS5')", [], |r| {
                    r.get(0)
                })?;
        if !fts5 {
            return Err(IndexError::NoFts5);
        }
        Ok(index)
    }

    /// Deletes an index file together with its `-wal`, `-shm` and `-journal` files. Missing files are not
    /// an error. Use it for a corrupt index, with no `Index` open on the file in this process.
    pub fn remove_files(path: impl AsRef<Path>) -> std::io::Result<()> {
        let path = path.as_ref();
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut p = path.as_os_str().to_owned();
            p.push(suffix);
            match std::fs::remove_file(PathBuf::from(p)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// The file this index was opened from; `None` for an in-memory index.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The fold version this connection was opened with.
    pub fn fold_version(&self) -> u32 {
        u32::try_from(self.fold_version).unwrap_or(0)
    }

    /// The SQLite journal mode in effect (`wal` for a file, `memory` in memory).
    pub fn journal_mode(&self) -> Result<String> {
        Ok(self
            .conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))?)
    }

    // ----- version and rebuild -------------------------------------------------------------

    /// Reads the file's schema and fold version.
    ///
    /// Errors with [`IndexError::NewerIndex`] if either is newer than this build's: the caller
    /// must not touch the index (runtime.md section 7).
    pub fn status(&self) -> Result<IndexStatus> {
        let has_meta: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'meta')",
            [],
            |r| r.get(0),
        )?;
        if !has_meta {
            let any: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name NOT LIKE 'sqlite_%')",
                [],
                |r| r.get(0),
            )?;
            return Ok(if any {
                IndexStatus::Outdated {
                    schema_version: 0,
                    fold_version: 0,
                }
            } else {
                IndexStatus::Empty
            });
        }
        let schema = self.meta_value("schema_version")?;
        let fold = self.meta_value("fold_version")?;
        let schema = schema.and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        let fold = fold.and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        if schema > SCHEMA_VERSION || fold > self.fold_version {
            return Err(IndexError::NewerIndex {
                found_schema: schema,
                found_fold: fold,
                schema: SCHEMA_VERSION,
                fold: self.fold_version,
            });
        }
        if schema == SCHEMA_VERSION && fold == self.fold_version {
            Ok(IndexStatus::Ready)
        } else {
            Ok(IndexStatus::Outdated {
                schema_version: schema,
                fold_version: fold,
            })
        }
    }

    /// Errors with [`IndexError::NotReady`] unless the index is [`IndexStatus::Ready`]. A cheap
    /// check for long-lived processes: another process may have rebuilt the file with a newer
    /// version since this one opened it.
    pub fn check_ready(&self) -> Result<()> {
        match self.status()? {
            IndexStatus::Ready => Ok(()),
            _ => Err(IndexError::NotReady),
        }
    }

    /// Builds the schema if the index is empty or outdated, in one write transaction (call it
    /// under the project write lock). Returns `true` if it built: the index is then empty and
    /// the caller must ingest every change file (see [`Index::rebuild`]), in the same
    /// transaction if it wants other processes never to see the empty index.
    ///
    /// The status is checked again inside the transaction, so when two processes race, the
    /// second one finds the work done and returns `false`.
    pub fn ensure_ready(&self) -> Result<bool> {
        self.write(|ix| match ix.status()? {
            IndexStatus::Ready => Ok(false),
            IndexStatus::Empty | IndexStatus::Outdated { .. } => {
                ix.reset_schema()?;
                Ok(true)
            }
        })
    }

    /// Drops every table and creates the schema again ("rebuild on demand",
    /// `matyan doctor --rebuild`), with a new epoch. The binding (`project`, `location`) and
    /// `seq` are carried over when the old `meta` table is readable. The index is then empty.
    ///
    /// Fails with [`IndexError::NewerIndex`], touching nothing, if a newer Matyan built the file
    /// (checked inside the transaction).
    pub fn reset(&self) -> Result<()> {
        self.write(|ix| {
            ix.status()?;
            ix.reset_schema()
        })
    }

    pub(crate) fn reset_schema(&self) -> Result<()> {
        let old = self.meta_map().unwrap_or_default();
        self.drop_all()?;
        self.conn.execute_batch(DDL)?;
        let seq = old
            .get("seq")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
            .max(self.txn_seq.get().unwrap_or(0));
        let mut meta: Vec<(&str, String)> = vec![
            ("schema_version", SCHEMA_VERSION.to_string()),
            ("fold_version", self.fold_version.to_string()),
            ("epoch", new_epoch()),
            ("seq", seq.to_string()),
            ("built_at", now_ms().to_string()),
            ("engine", ENGINE.to_string()),
            ("project_stale", "0".to_string()),
        ];
        for key in ["project", "location"] {
            if let Some(v) = old.get(key) {
                meta.push((key, v.clone()));
            }
        }
        for (k, v) in meta {
            self.set_meta(k, &v)?;
        }
        Ok(())
    }

    fn drop_all(&self) -> Result<()> {
        let objects = |conn: &Connection| -> Result<Vec<(String, String, String)>> {
            let mut stmt = conn.prepare(
                "SELECT type, name, coalesce(sql, '') FROM sqlite_master \
                 WHERE name NOT LIKE 'sqlite_%' AND type IN ('table', 'view', 'trigger')",
            )?;
            let rows = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        };
        let quote = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
        // Triggers and views first, then virtual tables (which drop their shadow tables), then
        // whatever tables remain.
        for (kind, name, sql) in objects(&self.conn)? {
            match kind.as_str() {
                "trigger" => self
                    .conn
                    .execute_batch(&format!("DROP TRIGGER IF EXISTS {}", quote(&name)))?,
                "view" => self
                    .conn
                    .execute_batch(&format!("DROP VIEW IF EXISTS {}", quote(&name)))?,
                _ if sql
                    .trim_start()
                    .to_ascii_uppercase()
                    .starts_with("CREATE VIRTUAL TABLE") =>
                {
                    self.conn
                        .execute_batch(&format!("DROP TABLE IF EXISTS {}", quote(&name)))?
                }
                _ => {}
            }
        }
        for (kind, name, _) in objects(&self.conn)? {
            if kind == "table" {
                self.conn
                    .execute_batch(&format!("DROP TABLE IF EXISTS {}", quote(&name)))?;
            }
        }
        Ok(())
    }

    /// Deletes every row but keeps the schema and the binding, with a new epoch. The caller
    /// then ingests every change file again.
    pub fn clear(&self) -> Result<()> {
        self.write(|ix| {
            for table in DATA_TABLES {
                ix.conn.execute(&format!("DELETE FROM {table}"), [])?;
            }
            ix.set_meta("epoch", &new_epoch())?;
            ix.set_meta("project_stale", "0")?;
            ix.txn_seq()?;
            Ok(())
        })
    }

    // ----- meta ----------------------------------------------------------------------------

    /// The whole `meta` table, typed.
    pub fn meta(&self) -> Result<IndexMeta> {
        let m = self.meta_map()?;
        let int = |k: &str| m.get(k).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        Ok(IndexMeta {
            schema_version: int("schema_version"),
            fold_version: int("fold_version"),
            project: m.get("project").cloned(),
            location: m.get("location").cloned(),
            epoch: m.get("epoch").cloned().unwrap_or_default(),
            seq: u64::try_from(int("seq")).unwrap_or(0),
            built_at_ms: u64::try_from(int("built_at")).unwrap_or(0),
            engine: m.get("engine").cloned().unwrap_or_default(),
        })
    }

    /// `epoch` and `seq`, in one cheap query.
    pub fn version(&self) -> Result<IndexVersion> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT key, value FROM meta WHERE key IN ('epoch', 'seq')")?;
        let mut version = IndexVersion {
            epoch: String::new(),
            seq: 0,
        };
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (k, v) = row?;
            if k == "epoch" {
                version.epoch = v;
            } else {
                version.seq = v.parse().unwrap_or(0);
            }
        }
        Ok(version)
    }

    /// The project and data location this index belongs to, if bound.
    pub fn binding(&self) -> Result<Option<(String, String)>> {
        Ok(
            match (self.meta_value("project")?, self.meta_value("location")?) {
                (Some(p), Some(l)) => Some((p, l)),
                _ => None,
            },
        )
    }

    /// Binds the index to a project and data location, replacing any earlier binding (the
    /// deliberate re-bind of `matyan doctor --rebuild`).
    pub fn bind(&self, project: &str, location: &str) -> Result<()> {
        self.write(|ix| {
            ix.set_meta("project", project)?;
            ix.set_meta("location", location)
        })
    }

    /// Checks that the index belongs to this project and location (runtime.md section 3,
    /// step 5). An unbound index is bound now. Errors with [`IndexError::BindingMismatch`].
    pub fn check_binding(&self, project: &str, location: &str) -> Result<()> {
        match self.binding()? {
            None => self.bind(project, location),
            Some((p, l)) if p == project && l == location => Ok(()),
            Some((p, l)) => Err(IndexError::BindingMismatch {
                found_project: p,
                found_location: l,
                project: project.to_string(),
                location: location.to_string(),
            }),
        }
    }

    pub(crate) fn meta_value(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .prepare_cached("SELECT value FROM meta WHERE key = ?1")?
            .query_row([key], |r| r.get(0))
            .optional()?)
    }

    pub(crate) fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn
            .prepare_cached(
                "INSERT INTO meta (key, value) VALUES (?1, ?2) \
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            )?
            .execute(params![key, value])?;
        Ok(())
    }

    fn meta_map(&self) -> Result<BTreeMap<String, String>> {
        let mut stmt = self.conn.prepare("SELECT key, value FROM meta")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<BTreeMap<String, String>>>()?;
        Ok(rows)
    }

    /// The `seq` of the current write transaction: `meta.seq` is bumped by one the first time a
    /// write transaction needs it, and every row written in that transaction gets the value.
    pub(crate) fn txn_seq(&self) -> Result<u64> {
        debug_assert_eq!(self.tx.get(), Tx::Write);
        if let Some(seq) = self.txn_seq.get() {
            return Ok(seq);
        }
        let seq = self
            .meta_value("seq")?
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
            + 1;
        self.set_meta("seq", &seq.to_string())?;
        self.txn_seq.set(Some(seq));
        Ok(seq)
    }

    // ----- transactions --------------------------------------------------------------------

    /// Runs `f` in one write transaction (`BEGIN IMMEDIATE`): committed if `f` returns `Ok`,
    /// rolled back if it returns `Err` or panics.
    ///
    /// Every SQLite write must happen under the project write lock (runtime.md section 7), so
    /// writers never wait on each other; `BEGIN IMMEDIATE` still waits up to [`BUSY_TIMEOUT`]
    /// for a checkpoint or a process that does not follow that rule.
    ///
    /// Every mutating method of `Index` runs in its own write transaction when called outside
    /// this one, and joins it when called inside. A nested `write` joins the outer
    /// transaction too. Calling it inside [`Index::read`] fails with [`IndexError::WriteInRead`].
    pub fn write<T, E>(&self, f: impl FnOnce(&Index) -> std::result::Result<T, E>) -> Result<T, E>
    where
        E: From<IndexError>,
    {
        match self.tx.get() {
            Tx::Write => return f(self),
            Tx::Read => return Err(IndexError::WriteInRead.into()),
            Tx::None => {}
        }
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(IndexError::from)?;
        self.tx.set(Tx::Write);
        let guard = TxGuard {
            index: self,
            done: false,
        };
        let value = f(self)?;
        guard.commit()?;
        Ok(value)
    }

    /// Runs `f` in one read transaction, so all its queries see one consistent snapshot even
    /// while another process commits (WAL). Nested calls, and calls inside [`Index::write`],
    /// join the outer transaction.
    pub fn read<T, E>(&self, f: impl FnOnce(&Index) -> std::result::Result<T, E>) -> Result<T, E>
    where
        E: From<IndexError>,
    {
        if self.tx.get() != Tx::None {
            return f(self);
        }
        self.conn.execute_batch("BEGIN").map_err(IndexError::from)?;
        self.tx.set(Tx::Read);
        let guard = TxGuard {
            index: self,
            done: false,
        };
        let value = f(self)?;
        guard.commit()?;
        Ok(value)
    }
}

/// Ends a transaction: `COMMIT` through [`TxGuard::commit`], `ROLLBACK` when dropped otherwise
/// (an error or a panic).
struct TxGuard<'a> {
    index: &'a Index,
    done: bool,
}

impl TxGuard<'_> {
    fn commit(mut self) -> Result<()> {
        self.index.conn.execute_batch("COMMIT")?;
        self.done = true;
        Ok(())
    }
}

impl Drop for TxGuard<'_> {
    fn drop(&mut self) {
        if !self.done && !self.index.conn.is_autocommit() {
            let _ = self.index.conn.execute_batch("ROLLBACK");
        }
        self.index.tx.set(Tx::None);
        self.index.txn_seq.set(None);
    }
}

/// Milliseconds since the Unix epoch, from the system clock.
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// 16 random hex characters. The randomness comes from std's per-process random hash keys
/// (seeded by the OS), mixed with the time and the process ID; an epoch only has to differ
/// from the previous one.
fn new_epoch() -> String {
    use std::hash::{BuildHasher, RandomState};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let value = RandomState::new().hash_one((nanos, std::process::id()));
    format!("{value:016x}")
}

/// `u64` to SQLite's `i64`, saturating.
pub(crate) fn sql_int(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

/// SQLite's `i64` to `u64`; negative values (never written) become 0.
pub(crate) fn from_sql_int(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_index_can_move_to_another_thread() {
        fn assert_send<T: Send>() {}
        assert_send::<super::Index>();
    }
}
