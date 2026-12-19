//! Matyan's core: the data model, canonical encoding, the hybrid logical clock and (soon) the
//! fold. Pure: no IO, no clock reads, no randomness. Callers pass those in.
//!
//! The contract is `docs/spec/format.md`; the golden test vectors in `docs/spec/testvectors/`
//! are normative too.

pub mod canonical;
pub mod hlc;
pub mod ids;
pub mod layout;
pub mod model;
pub mod state;
pub mod validate;

pub use hlc::Hlc;
pub use ids::{ChangeId, OpId, ReplicaId, TicketId};
pub use model::{Actor, ActorKind, Change, ChangeRecord, EncodedChange, Op};
pub use state::{
    Ask, Claim, Conflict, ConflictKind, FieldValue, Note, ProjectState, State, TicketState,
};
pub use validate::{InvalidReason, ValidationError};
