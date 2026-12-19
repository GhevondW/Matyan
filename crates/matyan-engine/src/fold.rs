//! The fold, from `matyan_core` (format.md section 8). Everything in the engine reaches it
//! through this module.

use matyan_core::causality::saw;
use matyan_core::{ChangeRecord, TicketId};

pub use matyan_core::FOLD_VERSION;
pub use matyan_core::fold::{fold_project, fold_ticket};

/// The version text of change `change` for a ticket (format.md 8.5): the description of the
/// fold of that change together with every change it saw. `changes` are the ticket's changes.
pub fn version_text(changes: &[ChangeRecord], ticket: &TicketId, change: &str) -> Option<String> {
    let b = changes.iter().find(|r| r.id.as_str() == change)?;
    let past: Vec<ChangeRecord> = changes
        .iter()
        .filter(|r| r.id == b.id || saw(b, r))
        .cloned()
        .collect();
    Some(fold_ticket(ticket, &past).description.text)
}
