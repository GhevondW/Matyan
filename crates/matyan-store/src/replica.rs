//! The replica ID in `<state dir>/replica.json` (format.md section 6, runtime.md section 4).
//!
//! ```json
//! {"created":"2026-12-20T10:00:01.123Z","id":"k3m9x2q7pa","machine":"laptop","path":"/abs/state"}
//! ```
//!
//! A replica ID is bound to the canonical absolute path of its state dir and, when the caller
//! names one, to the machine name. If either differs from what is recorded (a copied repo, a
//! restored backup, a home directory synced to another machine), a new ID is created: the old
//! ID's changes stay and count as another replica's. Open the replica under the write lock.

use std::fmt;
use std::path::Path;

use matyan_core::ReplicaId;
use matyan_core::ids::encode_base32;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::fsutil;

/// The file name in the state dir.
pub const REPLICA_FILE: &str = "replica.json";
/// The length of a new replica ID.
pub const REPLICA_ID_LEN: usize = 10;

/// The content of `replica.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replica {
    /// The replica ID.
    pub id: ReplicaId,
    /// The canonical absolute state dir the ID is bound to.
    pub path: String,
    /// When the ID was created, RFC 3339 UTC.
    pub created: String,
    /// The machine name the ID is bound to, if one was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
}

/// Why a replica ID was replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegenerateReason {
    /// `replica.json` could not be read or parsed.
    Unreadable(String),
    /// The state dir is not at the recorded path any more.
    Moved { from: String },
    /// The machine name differs from the recorded one.
    MachineChanged { from: String },
    /// Another state dir writes with the same ID (an incoming change carried it; runtime.md
    /// section 4, step 4). The engine passes this to [`regenerate_replica`].
    Duplicate,
}

impl fmt::Display for RegenerateReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegenerateReason::Unreadable(why) => write!(f, "replica.json was unreadable ({why})"),
            RegenerateReason::Moved { from } => {
                write!(f, "the state directory was copied or moved from {from}")
            }
            RegenerateReason::MachineChanged { from } => {
                write!(f, "the machine name changed from {from:?}")
            }
            RegenerateReason::Duplicate => {
                write!(
                    f,
                    "another copy of this state directory writes with the same ID"
                )
            }
        }
    }
}

/// How [`open_replica`] got its ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplicaOrigin {
    /// Read from `replica.json`, unchanged.
    Existing,
    /// There was no `replica.json`; a new ID was created.
    Created,
    /// The recorded ID could not be used; a new one replaced it.
    Regenerated {
        previous: Option<ReplicaId>,
        reason: RegenerateReason,
    },
}

/// The result of [`open_replica`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedReplica {
    pub replica: Replica,
    pub origin: ReplicaOrigin,
}

/// A new random replica ID: 10 characters of [`matyan_core::ids::ID_ALPHABET`] from OS
/// randomness.
pub fn new_replica_id() -> Result<ReplicaId> {
    let mut bytes = [0u8; (REPLICA_ID_LEN * 5).div_ceil(8)];
    getrandom::fill(&mut bytes).map_err(|e| Error::Random(e.to_string()))?;
    Ok(ReplicaId::new_unchecked(encode_base32(
        &bytes,
        REPLICA_ID_LEN,
    )))
}

/// Reads the replica ID of `state_dir`, creating the directory and the ID if needed, and replacing
/// the ID if the state dir moved or (when `machine` is given) the machine name changed. Call it
/// under the write lock.
pub fn open_replica(state_dir: &Path, machine: Option<&str>) -> Result<OpenedReplica> {
    fsutil::create_dir_all(state_dir)?;
    let here = fsutil::path_string(&fsutil::canonicalize(state_dir)?);
    let file = state_dir.join(REPLICA_FILE);
    let (previous, reason) = match read_replica(&file)? {
        None => (None, None),
        Some(Err(why)) => (None, Some(RegenerateReason::Unreadable(why))),
        Some(Ok(r)) => match mismatch(&r, &here, machine) {
            None => {
                return Ok(OpenedReplica {
                    replica: r,
                    origin: ReplicaOrigin::Existing,
                });
            }
            Some(reason) => (Some(r.id), Some(reason)),
        },
    };
    let replica = write_new(state_dir, &here, machine)?;
    let origin = match reason {
        None => ReplicaOrigin::Created,
        Some(reason) => ReplicaOrigin::Regenerated { previous, reason },
    };
    Ok(OpenedReplica { replica, origin })
}

/// Replaces the replica ID of `state_dir` with a new one, for example after a duplicate was
/// detected. Call it under the write lock.
pub fn regenerate_replica(state_dir: &Path, machine: Option<&str>) -> Result<Replica> {
    fsutil::create_dir_all(state_dir)?;
    let here = fsutil::path_string(&fsutil::canonicalize(state_dir)?);
    write_new(state_dir, &here, machine)
}

/// Why the recorded replica can't be used here, if it can't.
fn mismatch(r: &Replica, here: &str, machine: Option<&str>) -> Option<RegenerateReason> {
    if r.path != here {
        return Some(RegenerateReason::Moved {
            from: r.path.clone(),
        });
    }
    match (machine, &r.machine) {
        (Some(now), Some(was)) if now != was => {
            Some(RegenerateReason::MachineChanged { from: was.clone() })
        }
        _ => None,
    }
}

/// `None` if missing; `Some(Err(why))` if unreadable as a replica record.
fn read_replica(file: &Path) -> Result<Option<Result<Replica, String>>> {
    let Some(bytes) = fsutil::read_optional(file)? else {
        return Ok(None);
    };
    Ok(Some(
        serde_json::from_slice::<Replica>(&bytes).map_err(|e| e.to_string()),
    ))
}

fn write_new(state_dir: &Path, here: &str, machine: Option<&str>) -> Result<Replica> {
    let replica = Replica {
        id: new_replica_id()?,
        path: here.to_string(),
        created: fsutil::format_utc(fsutil::now_ms()),
        machine: machine.map(str::to_string),
    };
    let mut json = serde_json::to_vec(&replica).expect("a Replica always serializes");
    json.push(b'\n');
    fsutil::write_atomic(&state_dir.join(REPLICA_FILE), &json)?;
    Ok(replica)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn ids_are_ten_alphabet_chars_and_differ() {
        let a = new_replica_id().unwrap();
        let b = new_replica_id().unwrap();
        assert_eq!(a.as_str().len(), REPLICA_ID_LEN);
        assert!(ReplicaId::parse(a.as_str()).is_ok());
        assert!(
            a.as_str()
                .bytes()
                .all(|c| matyan_core::ids::ID_ALPHABET.contains(&c))
        );
        assert_ne!(a, b);
    }

    #[test]
    fn created_once_then_stable() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let first = open_replica(&state, Some("laptop")).unwrap();
        assert_eq!(first.origin, ReplicaOrigin::Created);
        let again = open_replica(&state, Some("laptop")).unwrap();
        assert_eq!(again.origin, ReplicaOrigin::Existing);
        assert_eq!(again.replica, first.replica);
        assert_eq!(
            first.replica.path,
            fsutil::path_string(&fsutil::canonicalize(&state).unwrap())
        );
        let raw: serde_json::Value =
            serde_json::from_slice(&fs::read(state.join(REPLICA_FILE)).unwrap()).unwrap();
        assert_eq!(raw["id"], first.replica.id.as_str());
        assert_eq!(raw["machine"], "laptop");
        assert!(raw["created"].as_str().unwrap().ends_with('Z'));
    }

    #[test]
    fn a_copied_state_dir_gets_a_new_id() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        let original = open_replica(&a, None).unwrap().replica;
        fs::create_dir_all(&b).unwrap();
        fs::copy(a.join(REPLICA_FILE), b.join(REPLICA_FILE)).unwrap();

        let copy = open_replica(&b, None).unwrap();
        assert_ne!(copy.replica.id, original.id);
        assert!(matches!(
            copy.origin,
            ReplicaOrigin::Regenerated {
                previous: Some(ref p),
                reason: RegenerateReason::Moved { .. }
            } if *p == original.id
        ));
        // The original keeps its ID.
        assert_eq!(open_replica(&a, None).unwrap().replica.id, original.id);
        // And the copy is stable from now on.
        assert_eq!(open_replica(&b, None).unwrap().replica.id, copy.replica.id);
    }

    #[test]
    fn a_new_machine_name_gets_a_new_id() {
        let dir = tempfile::tempdir().unwrap();
        let first = open_replica(dir.path(), Some("laptop")).unwrap().replica;
        // No machine given: no machine check.
        assert_eq!(open_replica(dir.path(), None).unwrap().replica.id, first.id);
        let moved = open_replica(dir.path(), Some("desktop")).unwrap();
        assert_ne!(moved.replica.id, first.id);
        assert!(matches!(
            moved.origin,
            ReplicaOrigin::Regenerated {
                reason: RegenerateReason::MachineChanged { .. },
                ..
            }
        ));
        assert_eq!(moved.replica.machine.as_deref(), Some("desktop"));
    }

    #[test]
    fn an_unreadable_file_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(REPLICA_FILE), b"{not json").unwrap();
        let r = open_replica(dir.path(), None).unwrap();
        assert!(matches!(
            r.origin,
            ReplicaOrigin::Regenerated {
                previous: None,
                reason: RegenerateReason::Unreadable(_)
            }
        ));
        fs::write(
            dir.path().join(REPLICA_FILE),
            br#"{"id":"NOT VALID","path":"x","created":"y"}"#,
        )
        .unwrap();
        assert!(matches!(
            open_replica(dir.path(), None).unwrap().origin,
            ReplicaOrigin::Regenerated { .. }
        ));
    }

    #[test]
    fn regenerate_always_changes_the_id() {
        let dir = tempfile::tempdir().unwrap();
        let first = open_replica(dir.path(), None).unwrap().replica;
        let second = regenerate_replica(dir.path(), None).unwrap();
        assert_ne!(first.id, second.id);
        assert_eq!(open_replica(dir.path(), None).unwrap().replica, second);
    }
}
