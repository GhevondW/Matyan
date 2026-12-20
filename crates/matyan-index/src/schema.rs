//! The SQL schema (runtime.md section 7).

/// The version of the tables below. Any change to them bumps it. The fold's version is stored
/// next to it (`meta.fold_version`); together they are the index's version (runtime.md
/// section 7: "`schema_version` covers both the tables and the fold code").
pub const SCHEMA_VERSION: i64 = 2;

/// The tables, created in one go by a build or rebuild.
///
/// HLCs are stored as two integers, `<name>_wall` (milliseconds) and `<name>_counter`, so that
/// SQL orders them numerically. Booleans are 0/1. JSON columns hold canonical JSON.
pub(crate) const DDL: &str = r#"
-- The shape of `meta` never changes, so any version can read another version's versions.
CREATE TABLE meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) WITHOUT ROWID;

-- Every ingested change. `bytes` is the exact file (canonical JSON and one line feed), so a
-- lost file can be restored and every change can be re-read without the data dir.
CREATE TABLE changes (
    id              TEXT NOT NULL UNIQUE,
    path            TEXT NOT NULL UNIQUE,
    hlc_wall        INTEGER NOT NULL,
    hlc_counter     INTEGER NOT NULL,
    replica         TEXT NOT NULL,
    actor_id        TEXT NOT NULL,
    actor_kind      TEXT NOT NULL,
    v               INTEGER NOT NULL,
    seen            TEXT NOT NULL,
    bytes           BLOB NOT NULL,
    size            INTEGER NOT NULL,
    mtime_ns        INTEGER,
    committed       INTEGER NOT NULL,
    has_project_ops INTEGER NOT NULL,
    ingested_ms     INTEGER NOT NULL,
    seq             INTEGER NOT NULL
);
CREATE INDEX changes_order ON changes (hlc_wall, hlc_counter, replica, id);
CREATE INDEX changes_project ON changes (hlc_wall, hlc_counter, replica, id)
    WHERE has_project_ops = 1;
CREATE INDEX changes_pending ON changes (committed) WHERE committed = 0;

-- Every op. `ticket` is set for ticket ops only (format.md section 7); an `ask` that names a
-- ticket as a reference is a project op and has no `ticket` here. `field` is the field of
-- set/add/remove and the key of config. `op` is the op's canonical JSON, unknown keys included.
CREATE TABLE ops (
    change_id TEXT NOT NULL,
    idx       INTEGER NOT NULL,
    t         TEXT NOT NULL,
    ticket    TEXT,
    field     TEXT,
    op        TEXT NOT NULL,
    UNIQUE (change_id, idx)
);
CREATE INDEX ops_ticket ON ops (ticket, change_id) WHERE ticket IS NOT NULL;

-- Per replica: its greatest HLC and its number of changes. `last` for HLC generation and the
-- values of `seen` in O(number of replicas).
CREATE TABLE replicas (
    replica     TEXT PRIMARY KEY,
    max_wall    INTEGER NOT NULL,
    max_counter INTEGER NOT NULL,
    count       INTEGER NOT NULL
) WITHOUT ROWID;

-- Folded tickets: queryable columns plus the whole state as canonical JSON. `rid` is the
-- rowid of the ticket's row in `search`.
CREATE TABLE tickets (
    rid                     INTEGER PRIMARY KEY,
    id                      TEXT NOT NULL UNIQUE,
    "exists"                INTEGER NOT NULL,
    deleted                 INTEGER NOT NULL,
    title                   TEXT NOT NULL,
    status                  TEXT,
    category                TEXT NOT NULL,
    priority                INTEGER NOT NULL,
    assignee                TEXT,
    type                    TEXT,
    created_wall            INTEGER,
    created_counter         INTEGER,
    created_by              TEXT,
    created_op              TEXT,
    updated_wall            INTEGER,
    updated_counter         INTEGER,
    updated_by              TEXT,
    desc_head               TEXT,
    holder                  TEXT,
    holder_op               TEXT,
    holder_since_wall       INTEGER,
    holder_since_counter    INTEGER,
    holder_change           TEXT,
    lease_expires_ms        INTEGER,
    holder_ingested_ms      INTEGER,
    holder_local_expires_ms INTEGER,
    labels                  TEXT NOT NULL,
    deps                    TEXT NOT NULL,
    open_conflicts          INTEGER NOT NULL,
    state                   TEXT NOT NULL,
    seq                     INTEGER NOT NULL
);
CREATE INDEX tickets_next ON tickets (deleted, category, priority, created_wall, created_counter);
CREATE INDEX tickets_seq ON tickets (seq);
CREATE INDEX tickets_holder ON tickets (holder) WHERE holder IS NOT NULL;

CREATE TABLE ticket_sets (
    ticket TEXT NOT NULL,
    field  TEXT NOT NULL,
    value  TEXT NOT NULL,
    PRIMARY KEY (ticket, field, value)
) WITHOUT ROWID;
CREATE INDEX ticket_sets_value ON ticket_sets (field, value);

-- Notes in total order (`ord`), including the synthetic `rev:` notes.
CREATE TABLE notes (
    ticket      TEXT NOT NULL,
    ord         INTEGER NOT NULL,
    op_id       TEXT NOT NULL,
    hlc_wall    INTEGER NOT NULL,
    hlc_counter INTEGER NOT NULL,
    actor_id    TEXT NOT NULL,
    kind        TEXT NOT NULL,
    body        TEXT NOT NULL,
    UNIQUE (ticket, ord)
);
CREATE INDEX notes_kind ON notes (kind, hlc_wall, hlc_counter);

-- Conflicts in the order the fold recorded them (`ord`). `seq` is the ingest that first
-- found the conflict.
CREATE TABLE conflicts (
    id          TEXT NOT NULL,
    ticket      TEXT NOT NULL,
    ord         INTEGER NOT NULL,
    kind        TEXT NOT NULL,
    field       TEXT,
    candidates  TEXT NOT NULL,
    result_op   TEXT,
    resolved_by TEXT,
    seq         INTEGER NOT NULL,
    PRIMARY KEY (ticket, ord)
);
CREATE INDEX conflicts_id ON conflicts (id);
CREATE INDEX conflicts_seq ON conflicts (seq);

CREATE TABLE config (
    key         TEXT PRIMARY KEY,
    value       TEXT NOT NULL,
    op_id       TEXT NOT NULL,
    hlc_wall    INTEGER NOT NULL,
    hlc_counter INTEGER NOT NULL,
    actor_id    TEXT NOT NULL
);

CREATE TABLE asks (
    op_id          TEXT PRIMARY KEY,
    replica        TEXT,
    question       TEXT NOT NULL,
    options        TEXT NOT NULL,
    ticket         TEXT,
    actor_id       TEXT NOT NULL,
    hlc_wall       INTEGER NOT NULL,
    hlc_counter    INTEGER NOT NULL,
    answer         TEXT,
    answer_op      TEXT,
    answer_actor   TEXT,
    answer_wall    INTEGER,
    answer_counter INTEGER
);

-- Full-text search: rowid = tickets.rid. `body` is the description, the notes and the labels.
CREATE VIRTUAL TABLE search USING fts5 (
    ticket UNINDEXED,
    title,
    body,
    tokenize = 'unicode61 remove_diacritics 2'
);

-- The refresh fast path (runtime.md section 6, step 2).
CREATE TABLE dirs (
    path         TEXT PRIMARY KEY,
    mtime_ns     INTEGER NOT NULL,
    listed_at_ms INTEGER NOT NULL
);

-- Invalid files that block the project (runtime.md section 6, step 4).
CREATE TABLE rejected (
    path          TEXT PRIMARY KEY,
    reason        TEXT NOT NULL,
    checked_at_ms INTEGER NOT NULL
);

-- Tickets whose changes were ingested but whose folded state was not stored yet. Normally
-- empty after each write transaction; it lets a caller that crashed or forgot to refold
-- catch up (`Index::stale`, `Index::refold_stale`).
CREATE TABLE stale_tickets (
    ticket TEXT PRIMARY KEY
) WITHOUT ROWID;
"#;
