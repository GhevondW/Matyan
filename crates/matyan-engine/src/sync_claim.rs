//! Sync before claim (mcp.md section 3.5; runtime.md section 14). When the project setting
//! `sync_before_claim` is true, `claim` and `next` with `claim` sync before deciding, so that a
//! claim pushed by another machine is respected, and again after writing, to push the claim.
//! A failed sync never blocks the claim: it goes ahead locally with the `sync_failed` notice
//! (or `sync_refused` when the remote's data failed the gate).

use serde::Serialize;

use crate::error::{Error, ErrorCode, Result};
use crate::open::Engine;
use crate::sync::SyncOptions;

/// What the syncs around a claim did (the response's `sync:` line).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ClaimSync {
    /// Changes received by both syncs.
    pub received: usize,
    /// The sync after the claim succeeded, so other machines can see the claim.
    pub pushed: bool,
    /// Why a sync failed (`sync_failed`), if one did.
    pub failed: Option<String>,
    /// The remote's data failed the gate (`sync_refused`).
    pub refused: bool,
}

impl ClaimSync {
    /// `sync: received <n> changes; claim pushed` (or `claim not pushed`).
    pub fn line(&self) -> String {
        format!(
            "sync: received {} change{}; claim {}",
            self.received,
            if self.received == 1 { "" } else { "s" },
            if self.pushed { "pushed" } else { "not pushed" }
        )
    }
}

impl Engine {
    /// Step 1 of mcp.md 3.5, before a claim: `Some` when `sync_before_claim` applies (the
    /// setting is on, the project syncs through git with a remote, and it is trusted).
    /// Untrusted and invalid local data are returned as errors, since the claim would fail
    /// the same way.
    pub(crate) fn claim_sync_before(&mut self) -> Result<Option<ClaimSync>> {
        if !self.trusted || self.remote().is_none() {
            return Ok(None);
        }
        if !self.project_settings()?.sync_before_claim {
            return Ok(None);
        }
        let mut cs = ClaimSync::default();
        match self.sync(&SyncOptions::default()) {
            Ok(r) => cs.received += r.received,
            Err(e) if matches!(e.code, ErrorCode::Untrusted | ErrorCode::InvalidData) => {
                return Err(e);
            }
            Err(e) => self.note_claim_sync_failure(&mut cs, &e),
        }
        Ok(Some(cs))
    }

    /// Step 3 of mcp.md 3.5, after the claim was written: push it. Never fails the claim.
    pub(crate) fn claim_sync_after(&mut self, cs: &mut ClaimSync) {
        match self.sync(&SyncOptions::default()) {
            Ok(r) => {
                cs.received += r.received;
                cs.pushed = true;
            }
            Err(e) => self.note_claim_sync_failure(cs, &e),
        }
    }

    fn note_claim_sync_failure(&mut self, cs: &mut ClaimSync, e: &Error) {
        if e.code == ErrorCode::RemoteInvalid {
            cs.refused = true;
            let n = e.sync.as_ref().map(|s| s.rejected.len()).unwrap_or(0);
            self.warn(
                "sync_refused",
                None,
                format!(
                    "the last fetch brought {n} invalid change files; nothing was merged and local \
                     data is safe. Ask the human to run \"matyan doctor\"."
                ),
            );
            return;
        }
        let reason = match &e.sync {
            Some(r) => format!("{} ({})", e.message, r.status.as_str()),
            None => e.message.clone(),
        };
        let reason = reason.lines().next().unwrap_or("").to_string();
        cs.failed = Some(reason.clone());
        self.warn(
            "sync_failed",
            None,
            format!("{reason}; your claim is local only until the next sync."),
        );
    }
}
