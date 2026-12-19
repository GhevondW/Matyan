//! Fail closed on invalid data (format.md section 10): an invalid file, an unknown `v` and a
//! missing file each block the project, naming the file; `doctor` reports and repairs.

mod common;

use std::collections::BTreeMap;

use common::Fixture;
use matyan_core::canonical;
use matyan_engine::*;
use serde_json::json;

fn create(e: &mut Engine, title: &str) -> String {
    e.create(&CreateRequest {
        title: title.into(),
        ..Default::default()
    })
    .unwrap()
    .ticket
    .id
}

#[test]
fn an_invalid_file_blocks_open_and_doctor_quarantines_it() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(&mut e, "Before the bad file");
    let dir = f.data_dir();
    let month = std::fs::read_dir(dir.join("ops"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name()
        .to_string_lossy()
        .into_owned();
    let bad = format!("ops/{month}/20261220T000000000Z-0-{}.json", "0".repeat(32));
    std::fs::write(dir.join(&bad), b"{\"not\":\"a change\"}\n").unwrap();

    // Every operation fails closed, reads included, naming the file.
    let err = Engine::open(f.options(None)).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidData);
    assert_eq!(err.invalid_files.len(), 1);
    assert_eq!(err.invalid_files[0].path, bad);
    assert!(err.message.contains(&bad), "{}", err.message);
    let err = e.ticket(&id).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidData);
    let err = e.comment(&id, "no", None).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidData);

    // doctor opens it anyway and reports.
    let mut opts = f.options(None);
    opts.allow_blocked = true;
    let mut d = Engine::open(opts).unwrap();
    let report = d.doctor(DoctorOptions::default()).unwrap();
    let ops = report.checks.iter().find(|c| c.name == "ops").unwrap();
    assert_eq!(ops.level, Level::Fail);
    assert!(ops.details[0].contains(&bad), "{:?}", ops.details);
    assert!(ops.details[0].contains("local only"), "{:?}", ops.details);
    assert_eq!(report.exit_code(), 6);

    let report = d
        .doctor(DoctorOptions {
            quarantine: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(report.quarantined, vec![bad.clone()]);
    assert_eq!(report.exit_code(), 0, "{:#?}", report.checks);
    assert!(!dir.join(&bad).exists());
    // Open again, with every ticket.
    let mut e = f.human();
    assert_eq!(e.ticket(&id).unwrap().ticket.title, "Before the bad file");
}

#[test]
fn an_unknown_format_version_blocks() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    create(&mut e, "v1");
    let dir = f.data_dir();
    let value = json!({
        "v": 2, "hlc": "2026-12-20T00:00:00.000Z/0", "replica": "zz0ther0rep",
        "actor": {"kind": "human", "name": "bob", "machine": "desk"}, "seen": {},
        "ops": [{"t": "teleport", "ticket": "mt-0aaa"}]
    });
    let bytes = canonical::to_canonical(&value).unwrap();
    let id = canonical::change_id(&bytes);
    let rel = format!("ops/2026-12/20261220T000000000Z-0-{id}.json");
    std::fs::create_dir_all(dir.join("ops/2026-12")).unwrap();
    let mut file = bytes.clone();
    file.push(b'\n');
    std::fs::write(dir.join(&rel), file).unwrap();
    let err = e.list(&ListFilter::default()).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidData);
    assert_eq!(err.invalid_files[0].path, rel);
    assert_eq!(err.invalid_files[0].reason, "unsupported_version");
    std::fs::remove_file(dir.join(&rel)).unwrap();
    // Gone: the project opens again by itself.
    assert_eq!(e.list(&ListFilter::default()).unwrap().total, 1);
}

#[test]
fn a_missing_file_blocks_and_doctor_fix_restores_it() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(&mut e, "Will lose a file");
    e.comment(&id, "second change", None).unwrap();
    let files = f.change_files();
    let (victim, _) = files.last().unwrap().clone();
    let path = f.data_dir().join(&victim);
    std::fs::remove_file(&path).unwrap();
    let err = e.ticket(&id).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidData);
    assert_eq!(err.invalid_files[0].path, victim);
    assert_eq!(err.invalid_files[0].reason, "missing");

    let mut opts = f.options(None);
    opts.allow_blocked = true;
    let mut d = Engine::open(opts).unwrap();
    let r = d
        .doctor(DoctorOptions {
            fix: true,
            ..Default::default()
        })
        .unwrap();
    assert!(r.fixed.iter().any(|x| x.contains(&victim)), "{:?}", r.fixed);
    assert!(path.exists());
    assert_eq!(r.exit_code(), 0, "{:#?}", r.checks);
    let mut e = f.human();
    assert_eq!(e.ticket(&id).unwrap().notes.len(), 1);
}

#[test]
fn a_deleted_data_dir_is_recreated_from_the_index() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(&mut e, "Survives");
    let dir = f.data_dir();
    std::fs::remove_dir_all(&dir).unwrap();
    let mut e2 = f.human();
    assert_eq!(e2.ticket(&id).unwrap().ticket.title, "Survives");
    assert!(dir.join("ops").exists());
    assert!(e2.take_warnings().iter().any(|w| w.kind == "restored"));
}

#[test]
fn a_crlf_converted_file_is_named_as_such() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    create(&mut e, "Line endings");
    let dir = f.data_dir();
    let change = matyan_core::Change {
        v: 1,
        hlc: matyan_core::Hlc::new(e.now_ms(), 9),
        replica: "zz0ther0rep".parse().unwrap(),
        actor: matyan_core::Actor {
            kind: matyan_core::ActorKind::Human,
            name: "bob".into(),
            machine: "desk".into(),
            model: None,
            session: None,
            extra: BTreeMap::new(),
        },
        seen: BTreeMap::new(),
        ops: vec![matyan_core::Op::Create {
            ticket: "mt-crxf".parse().unwrap(),
        }],
        extra: BTreeMap::new(),
    };
    let (rel, mut bytes, _) = matyan_core::validate::encode_valid(&change).unwrap();
    bytes.pop();
    bytes.extend_from_slice(b"\r\n");
    std::fs::create_dir_all(dir.join(&rel).parent().unwrap()).unwrap();
    std::fs::write(dir.join(&rel), &bytes).unwrap();
    let err = e.list(&ListFilter::default()).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidData);
    assert_eq!(err.invalid_files[0].reason, "crlf_converted");
    assert!(err.invalid_files[0].detail.contains("autocrlf"));
}

#[test]
fn doctor_rebuild_and_a_corrupt_index() {
    let f = Fixture::dir_mode();
    let mut e = f.human();
    let id = create(&mut e, "Indexed");
    let r = e
        .doctor(DoctorOptions {
            rebuild: true,
            ..Default::default()
        })
        .unwrap();
    assert!(r.fixed.iter().any(|x| x.contains("rebuilt")));
    assert_eq!(r.exit_code(), 0, "{:#?}", r.checks);
    drop(e);
    // A corrupt index file is deleted and rebuilt on open.
    let index = f.human().locations().index_path();
    for ext in ["", "-wal", "-shm"] {
        let mut p = index.clone().into_os_string();
        p.push(ext);
        let _ = std::fs::remove_file(p);
    }
    std::fs::write(&index, b"this is not a database at all, not even close").unwrap();
    let mut e = f.human();
    assert_eq!(e.ticket(&id).unwrap().ticket.title, "Indexed");
    let checks = e.doctor(DoctorOptions::default()).unwrap();
    assert_eq!(checks.exit_code(), 0);
    let _ = BTreeMap::<String, String>::new();
}
