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

/// The base text of the `desc` op in change `later` (format.md 8.5, step 1): the version text
/// of its base if `later` saw that change, otherwise `""`. For a description conflict, `later`
/// is the change of the later candidate, and this is the common base of the two versions.
pub fn desc_base_text(changes: &[ChangeRecord], ticket: &TicketId, later: &str) -> String {
    let Some(d) = changes.iter().find(|r| r.id.as_str() == later) else {
        return String::new();
    };
    let base = d.change.ops.iter().find_map(|op| match op {
        matyan_core::Op::Desc {
            ticket: t, base, ..
        } if t == ticket => base.clone(),
        _ => None,
    });
    match base {
        Some(b) => match changes.iter().find(|r| r.id == b) {
            Some(rec) if saw(d, rec) => {
                version_text(changes, ticket, b.as_str()).unwrap_or_default()
            }
            _ => String::new(),
        },
        None => String::new(),
    }
}
