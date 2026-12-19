//! The disposable SQLite index: ingest changes, refold tickets, answer queries.
//! It can always be rebuilt from the change files and is never committed.
//!
//! Specs: `docs/spec/runtime.md` (index section), `docs/spec/format.md` section 8.
