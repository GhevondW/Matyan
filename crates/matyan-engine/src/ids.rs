//! Ticket IDs (D15) and the ID forms clients accept (cli.md section 1, mcp.md section 4.2).

use std::sync::Arc;

use matyan_core::ids::encode_base32;
use matyan_core::{OpId, TicketId};
use matyan_index::Index;
use serde::Serialize;

use crate::error::{Error, ErrorCode, Result};

/// A source of random bytes; tests replace it to force collisions.
pub type RandomSource = Arc<dyn Fn(&mut [u8]) + Send + Sync>;

/// OS randomness.
pub fn os_random() -> RandomSource {
    Arc::new(|buf: &mut [u8]| {
        if getrandom::fill(buf).is_err() {
            let t = crate::clock::system_now_ms().to_le_bytes();
            for (i, b) in buf.iter_mut().enumerate() {
                *b = t[i % t.len()] ^ (i as u8).wrapping_mul(31);
            }
        }
    })
}

/// The number of random characters in a new ticket ID.
pub const TICKET_SUFFIX_LEN: usize = 5;

/// A new ticket ID: the prefix and 5 random characters, drawn again while `taken` says the ID
/// is in use (D15).
pub(crate) fn new_ticket_id(
    prefix: &str,
    random: &RandomSource,
    mut taken: impl FnMut(&TicketId) -> Result<bool>,
) -> Result<TicketId> {
    for _ in 0..64 {
        let mut bytes = [0u8; 4];
        random(&mut bytes);
        let suffix = encode_base32(&bytes, TICKET_SUFFIX_LEN);
        let id = TicketId::from_parts(prefix, &suffix)
            .map_err(|e| Error::internal(format!("cannot build a ticket ID: {e}")))?;
        if !taken(&id)? {
            return Ok(id);
        }
    }
    Err(Error::internal(
        "could not find an unused ticket ID after 64 draws",
    ))
}

/// The short ask ID (mcp.md 4.2): `q-` and the first 8 hex characters of the change ID, then
/// `.<index>` if the op index is not 0.
pub fn short_ask_id(op: &OpId) -> String {
    let hex = &op.change.as_str()[..8];
    if op.index == 0 {
        format!("q-{hex}")
    } else {
        format!("q-{hex}.{}", op.index)
    }
}

/// What an ID given by a client names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum Target {
    Ticket(TicketId),
    Conflict(String),
    Ask(OpId),
}

/// Resolves a ticket ID as given by a client: the full ID, the part after the dash, a unique
/// prefix with at least 3 characters after the dash, or an alias (`T-0003`, a ticket's
/// `alias:` link).
pub(crate) fn resolve_ticket(index: &Index, prefix: &str, input: &str) -> Result<TicketId> {
    let input = input.trim();
    if input.is_empty() {
        return Err(Error::arg("a ticket ID is required"));
    }
    let lower = input.to_ascii_lowercase();
    let full = if lower.contains('-') {
        lower.clone()
    } else {
        format!("{prefix}-{lower}")
    };
    if let Ok(id) = TicketId::parse(&full)
        && index.summary(&id)?.is_some_and(|s| s.exists)
    {
        return Ok(id);
    }
    // A unique prefix.
    if let Some((p, rest)) = full.split_once('-')
        && rest.len() >= 3
        && matyan_core::ids::is_prefix(p)
    {
        let matches: Vec<TicketId> = index
            .ticket_ids()?
            .into_iter()
            .filter(|t| t.as_str().starts_with(&full))
            .collect();
        let existing: Vec<TicketId> = index
            .summaries(&matches)?
            .into_iter()
            .filter(|s| s.exists)
            .map(|s| s.id)
            .collect();
        match existing.len() {
            1 => return Ok(existing[0].clone()),
            0 => {}
            _ => {
                let mut err = Error::new(
                    ErrorCode::Ambiguous,
                    format!(
                        "{input} matches {} tickets: {}",
                        existing.len(),
                        existing
                            .iter()
                            .map(TicketId::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                );
                err.matches = existing.iter().map(|t| t.to_string()).collect();
                return Err(err);
            }
        }
    }
    // An alias.
    let alias = format!("alias:{input}");
    let mut found = Vec::new();
    for id in index.ticket_ids()? {
        if let Some(t) = index.get_ticket(&id)?
            && t.exists
            && t.links().any(|l| l == alias)
        {
            found.push(id);
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(Error::not_found(format!("no ticket {input}"))),
        _ => {
            let mut err = Error::new(
                ErrorCode::Ambiguous,
                format!(
                    "the alias {input} names {} tickets: {}",
                    found.len(),
                    found
                        .iter()
                        .map(TicketId::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
            err.matches = found.iter().map(|t| t.to_string()).collect();
            Err(err)
        }
    }
}

/// Resolves an ask ID: a full op ID, or `q-` and at least 6 hex characters (optionally
/// `.<index>`), a unique prefix.
pub(crate) fn resolve_ask(index: &Index, input: &str) -> Result<OpId> {
    let input = input.trim();
    if let Ok(op) = input.parse::<OpId>() {
        return Ok(op);
    }
    let Some(rest) = input.strip_prefix("q-") else {
        return Err(Error::arg(format!("{input} is not an ask ID (q-...)")));
    };
    let (hex, idx) = match rest.split_once('.') {
        Some((h, i)) => (
            h,
            Some(
                i.parse::<u32>()
                    .map_err(|_| Error::arg(format!("{input}: bad op index")))?,
            ),
        ),
        None => (rest, None),
    };
    if hex.len() < 6 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(Error::arg(format!(
            "{input}: an ask ID is q- and at least 6 hex characters"
        )));
    }
    let hex = hex.to_ascii_lowercase();
    let matches: Vec<OpId> = index
        .asks(false)?
        .into_iter()
        .map(|a| a.id)
        .filter(|id| id.change.as_str().starts_with(&hex) && idx.is_none_or(|i| id.index == i))
        .collect();
    match matches.len() {
        1 => Ok(matches[0].clone()),
        0 => Err(Error::not_found(format!("no ask {input}"))),
        n => {
            let mut err = Error::new(ErrorCode::Ambiguous, format!("{input} matches {n} asks"));
            err.matches = matches.iter().map(short_ask_id).collect();
            Err(err)
        }
    }
}
