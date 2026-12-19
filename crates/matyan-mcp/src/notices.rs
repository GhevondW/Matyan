//! The notices of a response (mcp.md section 4.5): state notices when a state starts or
//! changes, event notices from the backend (each sent once; the engine's session tracks what
//! was delivered), in the order of the table, at most 10 per response with the rest held for the
//! next call.

use crate::backend::{NoticeLine, ProjectStatus};
use crate::format;

/// The kinds of mcp.md section 4.5, in the order notices are sent. Other kinds (engine
/// warnings such as `clock_skew`) come after them, in arrival order.
pub const ORDER: [&str; 10] = [
    "untrusted",
    "sync_refused",
    "claim_lost",
    "lease_expired",
    "conflict",
    "changed",
    "answered",
    "view_rejected",
    "sync_failed",
    "sync_stale",
];

fn rank(kind: &str) -> usize {
    ORDER.iter().position(|k| *k == kind).unwrap_or(ORDER.len())
}

/// The notices queued for one session.
#[derive(Debug, Clone, Default)]
pub struct NoticeQueue {
    pending: Vec<NoticeLine>,
    /// The `untrusted` state last sent (project, manifest dir).
    untrusted: Option<(String, String)>,
    /// The `sync_refused` state last sent.
    refused: Option<usize>,
    /// `sync_stale` is sent once per session.
    stale_sent: bool,
}

impl NoticeQueue {
    pub fn new() -> NoticeQueue {
        NoticeQueue::default()
    }

    /// Queues the state notices whose state started or changed.
    pub fn state(&mut self, s: &ProjectStatus) {
        if s.trusted {
            self.untrusted = None;
        } else {
            let now = (s.project.clone(), s.manifest_dir.clone());
            if self.untrusted.as_ref() != Some(&now) {
                self.untrusted = Some(now);
                self.push(NoticeLine {
                    kind: "untrusted".into(),
                    line: format::untrusted(s),
                });
            }
        }
        match s.sync_refused {
            None => self.refused = None,
            Some(n) if self.refused != Some(n) => {
                self.refused = Some(n);
                self.push(NoticeLine {
                    kind: "sync_refused".into(),
                    line: format::sync_refused(n),
                });
            }
            Some(_) => {}
        }
        if let Some(stale) = &s.sync_stale
            && !self.stale_sent
        {
            self.stale_sent = true;
            self.push(NoticeLine {
                kind: "sync_stale".into(),
                line: format::sync_stale(stale),
            });
        }
    }

    pub fn push(&mut self, n: NoticeLine) {
        self.pending.push(n);
    }

    /// The notice lines of this response: in table order, at most 10, then
    /// `! more: <n> notices held for the next call` when more are queued.
    pub fn take(&mut self) -> Vec<String> {
        self.pending.sort_by_key(|n| rank(&n.kind));
        let rest = self
            .pending
            .split_off(self.pending.len().min(format::limits::NOTICES));
        let send = std::mem::replace(&mut self.pending, rest);
        let mut lines: Vec<String> = send.into_iter().map(|n| n.line).collect();
        if !self.pending.is_empty() {
            lines.push(format::notices_held(self.pending.len()));
        }
        lines
    }

    /// How many notices are held for the next call.
    pub fn held(&self) -> usize {
        self.pending.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(kind: &str, i: usize) -> NoticeLine {
        NoticeLine {
            kind: kind.into(),
            line: format!("! {kind} {i}"),
        }
    }

    fn status(trusted: bool) -> ProjectStatus {
        ProjectStatus {
            project: "matyan".into(),
            manifest_dir: "/src/matyan".into(),
            trusted,
            ..Default::default()
        }
    }

    #[test]
    fn untrusted_is_sent_when_it_starts_or_changes() {
        let mut q = NoticeQueue::new();
        q.state(&status(false));
        assert_eq!(q.take().len(), 1);
        q.state(&status(false));
        assert!(q.take().is_empty());
        q.state(&status(true));
        q.state(&status(false));
        assert_eq!(q.take().len(), 1);
    }

    #[test]
    fn table_order_then_others() {
        let mut q = NoticeQueue::new();
        q.push(line("clock_skew", 0));
        q.push(line("answered", 1));
        q.push(line("claim_lost", 2));
        q.state(&status(false));
        let kinds: Vec<String> = q
            .take()
            .iter()
            .map(|l| l[2..].split([' ', ':']).next().unwrap().to_string())
            .collect();
        assert_eq!(kinds, ["untrusted", "claim_lost", "answered", "clock_skew"]);
    }

    #[test]
    fn ten_then_more_held() {
        let mut q = NoticeQueue::new();
        for i in 0..13 {
            q.push(line("conflict", i));
        }
        let lines = q.take();
        assert_eq!(lines.len(), 11);
        assert_eq!(lines[0], "! conflict 0");
        assert_eq!(lines[10], "! more: 3 notices held for the next call");
        assert_eq!(q.take().len(), 3);
        assert_eq!(q.held(), 0);
    }
}
