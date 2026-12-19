//! Matyan's local storage: manifest discovery, data locations, local state, the replica ID, the
//! global config, the trust store, locks and change-file IO.
//!
//! Specs: `docs/spec/format.md` sections 2–4 and 10, `docs/spec/runtime.md` sections 2–5, 8 and
//! 13. This crate never runs git and never reads the process environment except in
//! [`Env::from_process`]; callers pass in the git common dir and the environment.
//!
//! # Opening a project
//!
//! ```no_run
//! use matyan_store::{changes, config::Settings, lock::{Lock, LockOptions}, replica, trust};
//! use matyan_store::{Env, Locations, discover};
//! use std::collections::HashSet;
//!
//! fn open(git_common_dir: Option<&std::path::Path>) -> matyan_store::Result<()> {
//!     let env = Env::from_process();
//!     let cwd = std::env::current_dir().unwrap();
//!     let manifest = discover(&cwd, env.matyan_manifest.as_deref())?; // E_NO_PROJECT
//!     let home = env.matyan_home()?;
//!     let locs = Locations::resolve(&manifest, &home, git_common_dir)?;
//!     locs.prepare_local()?;
//!     let settings = Settings::load(&home, &env)?;
//!     let trusted = trust::is_trusted(&home, &locs)?;
//!
//!     let options = LockOptions {
//!         timeout: settings.lock_timeout,
//!         project: Some(locs.project.clone()),
//!         actor: Some(format!("{}/{}", settings.machine, settings.human)),
//!         ..LockOptions::default()
//!     };
//!     let lock = Lock::acquire(&locs.write_lock_path(), &options)?; // E_LOCKED
//!     let replica = replica::open_replica(&locs.state_dir, Some(&settings.machine))?;
//!     let known: HashSet<String> = HashSet::new(); // the index's `changes.path`
//!     let scan = changes::scan(&locs.project_dir, &known)?;
//!     scan.ensure_valid()?; // E_INVALID_DATA
//!     changes::remove_temp_files(&scan.temp_files)?;
//!     // ... ingest `scan.changes`, build a change, then:
//!     // changes::write_change(&locs.project_dir, &rel_path, &bytes)?;
//!     drop(lock);
//!     let _ = (trusted, replica);
//!     Ok(())
//! }
//! ```

pub mod changes;
pub mod config;
pub mod env;
pub mod error;
pub mod fsutil;
pub mod locations;
pub mod lock;
pub mod manifest;
pub mod replica;
pub mod trust;

pub use changes::{
    InvalidFile, LoadedChange, Scan, WriteOutcome, scan, validate_all, write_change,
};
pub use config::{GlobalConfig, Settings};
pub use env::Env;
pub use error::{Error, Result};
pub use locations::{DataKind, Locations};
pub use lock::{Lock, LockOptions, LockOwner};
pub use manifest::{DataLocation, Manifest, ManifestFile, discover};
pub use replica::{OpenedReplica, Replica, ReplicaOrigin, open_replica};
pub use trust::{TrustEntry, TrustHow, TrustStore};
