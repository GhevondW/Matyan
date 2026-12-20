//! Regression tests from the part 3 review (store): the lock-timeout bounds, location keys of
//! data dirs that don't exist yet, drive prefixes in manifest paths and checked joins.

use std::fs;
use std::path::Path;
use std::time::Duration;

use matyan_store::fsutil::{self, join_rel_checked};
use matyan_store::{DataLocation, Env, Error, Locations, Manifest, ManifestFile, Settings};

#[test]
fn a_huge_matyan_lock_timeout_is_an_error_not_a_panic() {
    let home = tempfile::tempdir().unwrap();
    let mut env = Env {
        matyan_machine: Some("laptop".into()),
        matyan_human: Some("alice".into()),
        ..Env::default()
    };
    // `1e20` overflows a Duration (it used to panic); `86401` is above the one-day limit that
    // `[lock] timeout_s` has, which keeps the sync lock's wait from overflowing.
    for huge in ["1e20", "1e300", "18446744073709549568", "86401"] {
        env.matyan_lock_timeout = Some(huge.into());
        let err = Settings::load(home.path(), &env).unwrap_err();
        assert!(matches!(err, Error::EnvVar { .. }), "{huge}: {err}");
        assert_eq!(err.code(), "E_ARG");
    }
    env.matyan_lock_timeout = Some("86400".into());
    let s = Settings::load(home.path(), &env).unwrap();
    assert_eq!(s.lock_timeout, Duration::from_secs(86_400));
}

fn dir_locations(root: &Path, data: &str) -> Locations {
    let code = root.join("code");
    fs::create_dir_all(&code).unwrap();
    let path = code.join(".matyan.toml");
    Manifest::new("web", "wb", DataLocation::parse(data).unwrap())
        .unwrap()
        .write(&path)
        .unwrap();
    let m = ManifestFile::load(&path).unwrap();
    Locations::resolve(&m, &root.join("home"), None).unwrap()
}

#[test]
fn a_dir_location_key_is_the_same_before_and_after_the_data_dir_exists() {
    let root = tempfile::tempdir().unwrap();
    let locs = dir_locations(root.path(), "dir:../tracker/data");
    let before = locs.location_key();
    locs.prepare_data_dir().unwrap();
    let after = locs.location_key();
    assert_eq!(before, after, "trust and the index binding use this key");
    let expected = fsutil::canonicalize(root.path())
        .unwrap()
        .join("tracker")
        .join("data");
    assert_eq!(after, format!("dir:{}", expected.to_string_lossy()));
}

#[test]
fn manifest_paths_with_a_drive_prefix_in_any_segment_are_refused() {
    for bad in [
        "repo:https://example.com/d.git#a/C:/x",
        "repo:https://example.com/d.git#a/c:x",
        "dir:data/D:/x",
        "dir:C:x",
    ] {
        let err = DataLocation::parse(bad).unwrap_err();
        assert!(err.to_string().contains("must be relative"), "{bad}: {err}");
    }
    for good in [
        "repo:https://example.com/d.git#.",
        "repo:https://example.com/d.git#teams/web",
        "repo:git@example.com:d.git#web",
        "dir:../tracker",
        "dir:data/ab:c",
    ] {
        DataLocation::parse(good).unwrap_or_else(|e| panic!("{good}: {e}"));
    }
}

#[test]
fn checked_joins_stay_inside_the_base() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    assert_eq!(join_rel_checked(&data, "").unwrap(), data);
    assert_eq!(
        join_rel_checked(&data, "web/ops/2026-12/x.json").unwrap(),
        data.join("web").join("ops").join("2026-12").join("x.json")
    );
    for bad in ["../../x/ops/2026-12/y.json", "web/../../x", "/abs", "C:/x"] {
        let err = join_rel_checked(&data, bad).unwrap_err();
        assert!(matches!(err, Error::UnsafePath { .. }), "{bad}: {err}");
    }
}
