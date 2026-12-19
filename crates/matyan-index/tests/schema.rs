//! Opening, versions, rebuild, binding, transactions, FTS5 and concurrency (WAL).

mod common;

use std::sync::{Arc, Barrier};

use common::*;
use matyan_index::{INDEX_FILE_NAME, Index, IndexError, IndexStatus, ListQuery, SCHEMA_VERSION};
use rusqlite::Connection;
use serde_json::json;

fn raw(index_path: &std::path::Path) -> Connection {
    Connection::open(index_path).unwrap()
}

#[test]
fn a_new_file_is_empty_until_built_then_ready() {
    let dir = tempfile::tempdir().unwrap();
    let index = Index::open_in_state_dir(dir.path(), 1).unwrap();
    let path = dir.path().join(INDEX_FILE_NAME);
    assert_eq!(index.path(), Some(path.as_path()));
    assert_eq!(index.status().unwrap(), IndexStatus::Empty);
    assert!(matches!(index.check_ready(), Err(IndexError::NotReady)));
    assert_eq!(index.journal_mode().unwrap(), "wal");

    assert!(index.ensure_ready().unwrap());
    assert_eq!(index.status().unwrap(), IndexStatus::Ready);
    assert!(!index.ensure_ready().unwrap(), "already built");
    index.check_ready().unwrap();

    let meta = index.meta().unwrap();
    assert_eq!(meta.schema_version, SCHEMA_VERSION);
    assert_eq!(meta.fold_version, 1);
    assert_eq!(meta.epoch.len(), 16);
    assert_eq!(meta.seq, 0);
    assert!(meta.built_at_ms > T0 - 86_400_000 * 365 * 10);
    assert!(meta.engine.starts_with("matyan "));
    assert_eq!(meta.project, None);
    drop(index);

    let again = Index::open(&path, 1).unwrap();
    assert_eq!(again.status().unwrap(), IndexStatus::Ready);
    assert_eq!(again.meta().unwrap().epoch, meta.epoch);
    let mode: String = raw(&path)
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal", "WAL is persistent in the file");
}

#[test]
fn an_older_index_is_rebuilt_from_scratch() {
    let (dir, index) = open_temp();
    let path = dir.path().join(INDEX_FILE_NAME);
    index.bind("matyan", "dir:/data").unwrap();
    index
        .ingest_and_refold(
            &items(&[change("rep1", hlc(1, 0), &[], vec![create("mt-aaaa")])]),
            1,
            mini_fold,
            mini_project_fold,
        )
        .unwrap();
    let old = index.meta().unwrap();
    drop(index);
    {
        let c = raw(&path);
        c.execute(
            "UPDATE meta SET value = '0' WHERE key = 'schema_version'",
            [],
        )
        .unwrap();
        // Leftovers of an older schema must disappear too.
        c.execute_batch(
            "CREATE TABLE legacy (x); CREATE VIEW legacy_view AS SELECT x FROM legacy; \
             CREATE VIRTUAL TABLE legacy_fts USING fts5 (body);",
        )
        .unwrap();
    }
    let index = Index::open(&path, 1).unwrap();
    assert_eq!(
        index.status().unwrap(),
        IndexStatus::Outdated {
            schema_version: 0,
            fold_version: 1
        }
    );
    assert!(index.ensure_ready().unwrap());
    assert_eq!(index.status().unwrap(), IndexStatus::Ready);
    assert_eq!(index.change_count().unwrap(), 0);
    assert!(index.ticket_ids().unwrap().is_empty());
    let leftovers: i64 = raw(&path)
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name LIKE 'legacy%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(leftovers, 0);
    let new = index.meta().unwrap();
    assert_ne!(new.epoch, old.epoch);
    assert_eq!(new.seq, old.seq, "seq carries over");
    assert_eq!(
        index.binding().unwrap(),
        Some(("matyan".into(), "dir:/data".into()))
    );
    drop(index);

    // A new fold version makes the index outdated as well.
    let index = Index::open(&path, 2).unwrap();
    assert_eq!(
        index.status().unwrap(),
        IndexStatus::Outdated {
            schema_version: SCHEMA_VERSION,
            fold_version: 1
        }
    );
    assert!(index.ensure_ready().unwrap());
    assert_eq!(index.meta().unwrap().fold_version, 2);
}

#[test]
fn a_newer_index_is_refused_and_left_untouched() {
    let (dir, index) = open_temp();
    let path = dir.path().join(INDEX_FILE_NAME);
    drop(index);
    raw(&path)
        .execute(
            "UPDATE meta SET value = '999' WHERE key = 'schema_version'",
            [],
        )
        .unwrap();
    let err = Index::open(&path, 1).unwrap_err();
    assert!(
        matches!(
            err,
            IndexError::NewerIndex {
                found_schema: 999,
                ..
            }
        ),
        "{err}"
    );
    assert!(err.to_string().contains("upgrade or restart"));
    let v: String = raw(&path)
        .query_row(
            "SELECT value FROM meta WHERE key = 'schema_version'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(v, "999");

    // A newer fold version is refused the same way.
    let dir2 = tempfile::tempdir().unwrap();
    let built = Index::open_in_state_dir(dir2.path(), 3).unwrap();
    built.ensure_ready().unwrap();
    drop(built);
    let err = Index::open_in_state_dir(dir2.path(), 2).unwrap_err();
    assert!(
        matches!(
            err,
            IndexError::NewerIndex {
                found_fold: 3,
                fold: 2,
                ..
            }
        ),
        "{err}"
    );
}

#[test]
fn a_corrupt_file_is_reported_and_can_be_removed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(INDEX_FILE_NAME);
    std::fs::write(
        &path,
        b"this is not a database, just some text that is long enough",
    )
    .unwrap();
    let err = Index::open(&path, 1).unwrap_err();
    assert!(err.is_corrupt(), "{err}");
    std::fs::write(dir.path().join("index.sqlite-wal"), b"x").unwrap();
    Index::remove_files(&path).unwrap();
    assert!(!path.exists());
    assert!(!dir.path().join("index.sqlite-wal").exists());
    Index::remove_files(&path).unwrap(); // missing files are fine
    let index = Index::open(&path, 1).unwrap();
    assert_eq!(index.status().unwrap(), IndexStatus::Empty);
}

#[test]
fn binding() {
    let (_dir, index) = open_temp();
    assert_eq!(index.binding().unwrap(), None);
    index
        .check_binding("matyan", "branch:/r/.git#matyan-data")
        .unwrap();
    index
        .check_binding("matyan", "branch:/r/.git#matyan-data")
        .unwrap();
    let err = index
        .check_binding("other", "branch:/r/.git#matyan-data")
        .unwrap_err();
    assert!(matches!(err, IndexError::BindingMismatch { .. }), "{err}");
    index.bind("other", "dir:/x").unwrap();
    index.check_binding("other", "dir:/x").unwrap();
}

#[test]
fn clear_empties_the_data_and_keeps_schema_and_binding() {
    let (_dir, index) = open_temp();
    index.bind("matyan", "dir:/d").unwrap();
    index
        .ingest_and_refold(
            &items(&[change(
                "rep1",
                hlc(1, 0),
                &[],
                vec![create("mt-aaaa"), config("k", json!(1))],
            )]),
            1,
            mini_fold,
            mini_project_fold,
        )
        .unwrap();
    let before = index.version().unwrap();
    index.clear().unwrap();
    let after = index.version().unwrap();
    assert_ne!(after.epoch, before.epoch);
    assert!(after.seq > before.seq);
    assert_eq!(index.status().unwrap(), IndexStatus::Ready);
    assert_eq!(index.change_count().unwrap(), 0);
    assert!(index.ticket_ids().unwrap().is_empty());
    assert!(index.search("anything", 5).unwrap().is_empty());
    assert_eq!(index.max_hlc().unwrap(), None);
    assert_eq!(index.get_project().unwrap(), Default::default());
    assert!(index.stale().unwrap().is_empty());
    assert_eq!(
        index.binding().unwrap(),
        Some(("matyan".into(), "dir:/d".into()))
    );
}

#[test]
fn fts5_is_compiled_into_the_bundled_sqlite() {
    let c = Connection::open_in_memory().unwrap();
    let options: Vec<String> = c
        .prepare("PRAGMA compile_options")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(options.iter().any(|o| o == "ENABLE_FTS5"), "{options:?}");
    let index = Index::open_in_memory(1).unwrap();
    assert!(index.ensure_ready().unwrap());
    assert_eq!(index.journal_mode().unwrap(), "memory");
}

#[test]
fn seq_moves_once_per_write_transaction() {
    let (_dir, index) = open_temp();
    let a = change("rep1", hlc(1, 0), &[], vec![create("mt-aaaa")]);
    let b = change("rep1", hlc(2, 0), &[], vec![create("mt-bbbb")]);
    let c = change("rep1", hlc(3, 0), &[], vec![create("mt-cccc")]);
    let seq = index
        .write(|ix| {
            let x = ix.ingest(&items(std::slice::from_ref(&a)), 1)?;
            let y = ix.ingest(&items(std::slice::from_ref(&b)), 1)?;
            ix.refold_stale(mini_fold, mini_project_fold)?;
            assert_eq!(x.seq, y.seq);
            Ok::<_, IndexError>(x.seq.unwrap())
        })
        .unwrap();
    assert_eq!(index.version().unwrap().seq, seq);
    assert_eq!(index.summary(&tid("mt-aaaa")).unwrap().unwrap().seq, seq);
    let next = index.ingest(&items(&[c]), 1).unwrap().seq.unwrap();
    assert_eq!(next, seq + 1);
    assert_eq!(index.change_file(&b.id).unwrap().unwrap().seq, seq);
}

#[test]
fn a_failed_or_panicking_write_rolls_back() {
    let (_dir, index) = open_temp();
    let a = change("rep1", hlc(1, 0), &[], vec![create("mt-aaaa")]);
    let err = index
        .write(|ix| {
            ix.ingest(&items(std::slice::from_ref(&a)), 1)?;
            ix.put_ticket(&ticket("mt-aaaa", "A", "todo", 2, 1))?;
            Err::<(), _>(IndexError::NotReady)
        })
        .unwrap_err();
    assert!(matches!(err, IndexError::NotReady));
    assert_eq!(index.change_count().unwrap(), 0);
    assert!(index.ticket_ids().unwrap().is_empty());
    assert_eq!(index.version().unwrap().seq, 0);

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        index
            .write(|ix| {
                ix.ingest(&items(std::slice::from_ref(&a)), 1)?;
                panic!("boom");
                #[allow(unreachable_code)]
                Ok::<(), IndexError>(())
            })
            .unwrap();
    }));
    assert!(panicked.is_err());
    assert_eq!(index.change_count().unwrap(), 0);
    // The index is usable again.
    index.ingest(&items(&[a]), 1).unwrap();
    assert_eq!(index.change_count().unwrap(), 1);
}

#[test]
fn writes_inside_a_read_snapshot_are_refused() {
    let (_dir, index) = open_temp();
    let a = change("rep1", hlc(1, 0), &[], vec![create("mt-aaaa")]);
    let err = index
        .read(|ix| ix.ingest(&items(std::slice::from_ref(&a)), 1))
        .unwrap_err();
    assert!(matches!(err, IndexError::WriteInRead), "{err}");
    index.ingest(&items(&[a]), 1).unwrap();
}

#[test]
fn readers_keep_their_snapshot_while_another_connection_commits() {
    let (dir, writer) = open_temp();
    let reader = Index::open_in_state_dir(dir.path(), 1).unwrap();
    let other = Index::open_in_state_dir(dir.path(), 1).unwrap();
    let a = change("rep1", hlc(1, 0), &[], vec![create("mt-aaaa")]);
    reader
        .read(|r| {
            assert_eq!(r.change_count()?, 0);
            // In WAL mode the writer commits while the reader holds its snapshot; with a
            // rollback journal this commit would wait for the reader and time out.
            writer.ingest_and_refold(
                &items(std::slice::from_ref(&a)),
                1,
                mini_fold,
                mini_project_fold,
            )?;
            assert_eq!(r.change_count()?, 0, "the snapshot does not move");
            assert!(r.ticket_ids()?.is_empty());
            assert_eq!(other.change_count()?, 1, "a new reader sees the commit");
            Ok::<_, IndexError>(())
        })
        .unwrap();
    assert_eq!(reader.change_count().unwrap(), 1);
    assert_eq!(reader.list(&ListQuery::default()).unwrap().len(), 1);
}

#[test]
fn threads_read_consistent_snapshots_while_one_writes() {
    let (dir, writer) = open_temp();
    const BATCHES: u32 = 40;
    let start = Arc::new(Barrier::new(3));
    let readers: Vec<_> = (0..2)
        .map(|_| {
            let path = dir.path().to_path_buf();
            let start = Arc::clone(&start);
            std::thread::spawn(move || {
                let index = Index::open_in_state_dir(&path, 1).unwrap();
                start.wait();
                let mut last = 0;
                loop {
                    let (count, tickets) = index
                        .read(|ix| {
                            let count = ix.change_count()?;
                            assert_eq!(ix.known_change_ids()?.len() as u64, count);
                            Ok::<_, IndexError>((count, ix.ticket_ids()?.len() as u64))
                        })
                        .unwrap();
                    assert!(count >= last, "counts never go back");
                    assert_eq!(tickets, count, "ingest and refold commit together");
                    last = count;
                    if count == u64::from(BATCHES) {
                        break;
                    }
                }
            })
        })
        .collect();
    start.wait();
    for i in 0..BATCHES {
        let t = format!("mt-{i:05}");
        let c = change("rep1", hlc(u64::from(i), 0), &[], vec![create(&t)]);
        writer
            .ingest_and_refold(&items(&[c]), 1, mini_fold, mini_project_fold)
            .unwrap();
    }
    for r in readers {
        r.join().unwrap();
    }
    assert_eq!(writer.change_count().unwrap(), u64::from(BATCHES));
}
