//! Matyan's core: the data model, canonical encoding, the hybrid logical clock, validation, the
//! fold and the query-time views. Pure: no IO, no clock reads, no randomness. Callers pass those
//! in.
//!
//! The contract is `docs/spec/format.md`; the golden test vectors in `docs/spec/testvectors/`
//! are normative too, and `tests/vectors.rs` runs all of them.

pub mod canonical;
pub mod causality;
pub mod dump;
pub mod fold;
pub mod hlc;
pub mod ids;
pub mod layout;
pub mod merge3;
pub mod model;
pub mod query;
pub mod state;
pub mod validate;

/// The version of the fold's semantics and of the state types it produces. It goes up whenever
/// either changes, so that an index built by another version is rebuilt.
pub const FOLD_VERSION: u32 = 1;

pub use fold::{fold, fold_project, fold_ticket};
pub use hlc::Hlc;
pub use ids::{ChangeId, OpId, ReplicaId, TicketId};
pub use model::{Actor, ActorKind, Change, ChangeRecord, EncodedChange, Op};
pub use state::{
    Ask, Claim, Conflict, ConflictKind, FieldValue, Note, ProjectState, State, TicketState,
};
pub use validate::{InvalidReason, ValidationError};
