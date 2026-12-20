//! An in-memory [`UiBackend`] for tests and demos. It records every write, applies the simple
//! effects of each (enough for the screens to show the result), and enforces the human-only
//! rule in agent mode as the engine does.

use std::collections::BTreeSet;

use matyan_core::Hlc;
use matyan_core::query::Settings;
use serde_json::Value;

use crate::backend::{
    NewTicket, ResolveChoice, SyncJob, TicketUpdate, UiBackend, UiError, WriteReport,
};
use crate::model::{
    AnswerInfo, AskInfo, ClaimInfo, ConflictKind, FieldInfo, Gate, InboxData, KnownProject,
    NoteInfo, ProjectInfo, Snapshot, StatusInfo, SyncReport, TicketDetail,
};

/// A write the fake received.
#[derive(Debug, Clone, PartialEq)]
pub enum Write {
    Create(NewTicket),
    Update(TicketUpdate),
    Claim {
        id: String,
        takeover: bool,
    },
    Release(String),
    Answer {
        ask: String,
        text: String,
    },
    View {
        id: String,
        original: String,
        edited: String,
    },
}

/// See the module documentation. Every field is public so tests can set up and change the
/// world; set `dirty` to make the next refresh report a change.
#[derive(Debug, Clone)]
pub struct FakeBackend {
    pub gate: Gate,
    pub project: ProjectInfo,
    pub me: String,
    pub settings: Settings,
    /// Tickets in creation order. `summary.conflicts` and `summary.asks` are computed.
    pub tickets: Vec<TicketDetail>,
    pub asks: Vec<AskInfo>,
    pub status: StatusInfo,
    /// What the next sync returns, and the steps it reports.
    pub sync_result: Result<SyncReport, UiError>,
    pub sync_steps: Vec<String>,
    pub writes: Vec<Write>,
    /// The next refresh reports a change.
    pub dirty: bool,
    /// The next write fails with this error.
    pub fail_next: Option<UiError>,
    /// Every refresh fails with this error while it is set.
    pub fail_refresh: Option<UiError>,
    /// Every snapshot fails with this error while it is set.
    pub fail_snapshot: Option<UiError>,
    /// Every read of one ticket fails with this error while it is set.
    pub fail_ticket: Option<UiError>,
    pub projects: Vec<KnownProject>,
    pub switched: Vec<String>,
    /// The HLC and time used for writes.
    pub clock: Hlc,
    pub lease_ms: u64,
    pub created: usize,
}

impl Default for FakeBackend {
    fn default() -> Self {
        FakeBackend {
            gate: Gate::Open,
            project: ProjectInfo {
                project: "matyan".into(),
                prefix: "mt".into(),
            },
            me: "desk/ghevond".into(),
            settings: Settings::default(),
            tickets: Vec::new(),
            asks: Vec::new(),
            status: StatusInfo {
                trusted: true,
                remote: Some("origin".into()),
                ahead: Some(0),
                behind: Some(0),
                ..StatusInfo::default()
            },
            sync_result: Ok(SyncReport::default()),
            sync_steps: vec![
                "commit".into(),
                "fetch".into(),
                "merge".into(),
                "push".into(),
            ],
            writes: Vec::new(),
            dirty: false,
            fail_next: None,
            fail_refresh: None,
            fail_snapshot: None,
            fail_ticket: None,
            projects: Vec::new(),
            switched: Vec::new(),
            clock: Hlc::new(1_798_000_000_000, 0),
            lease_ms: 1_800_000,
            created: 0,
        }
    }
}

impl FakeBackend {
    pub fn ticket_mut(&mut self, id: &str) -> Option<&mut TicketDetail> {
        self.tickets.iter_mut().find(|t| t.summary.id == id)
    }

    /// The updates written, in order.
    pub fn updates(&self) -> Vec<&TicketUpdate> {
        self.writes
            .iter()
            .filter_map(|w| match w {
                Write::Update(u) => Some(u),
                _ => None,
            })
            .collect()
    }

    fn fail(&mut self) -> Result<(), UiError> {
        match self.fail_next.take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    fn tick(&mut self) -> Hlc {
        self.clock = Hlc::new(self.clock.wall_ms + 1000, 0);
        self.clock
    }

    fn check_status(&self, status: &str) -> Result<(), UiError> {
        if !self.settings.is_known_status(status) {
            return Err(UiError::new(
                "E_UNKNOWN_STATUS",
                format!("unknown status {status}"),
            ));
        }
        if self.status.agent_mode && self.settings.is_human_only(status) {
            return Err(UiError::new(
                "E_HUMAN_ONLY",
                format!("only a human may set {status}"),
            ));
        }
        Ok(())
    }

    fn set(&mut self, idx: usize, field: &str, value: Value, hlc: Hlc) {
        let me = self.me.clone();
        let settings = self.settings.clone();
        let t = &mut self.tickets[idx];
        t.fields.insert(
            field.to_string(),
            FieldInfo {
                value: value.clone(),
                actor: me.clone(),
                hlc,
            },
        );
        let s = &mut t.summary;
        match field {
            "title" => s.title = value.as_str().unwrap_or("").to_string(),
            "status" => {
                s.status = value.as_str().unwrap_or("").to_string();
                s.category = settings.category(&s.status);
                s.status_by = Some(me);
            }
            "priority" => s.priority = value.as_u64().map(|p| p as u8),
            "assignee" => s.assignee = value.as_str().map(str::to_string),
            "type" => s.ticket_type = value.as_str().map(str::to_string),
            "deleted" => s.deleted = value.as_bool().unwrap_or(false),
            _ => {}
        }
        // A later informed write of the field resolves its field conflicts (format.md 8.7).
        t.conflicts.retain(|c| {
            !(c.kind == ConflictKind::Field && c.field.as_deref() == Some(field)
                || c.kind == ConflictKind::Delete && field == "deleted")
        });
    }
}

fn apply_set(set: &mut Vec<String>, changes: &[String]) {
    for c in changes {
        if let Some(x) = c.strip_prefix('+') {
            if !set.iter().any(|s| s == x) {
                set.push(x.to_string());
            }
        } else if let Some(x) = c.strip_prefix('-') {
            set.retain(|s| s != x);
        }
    }
}

impl UiBackend for FakeBackend {
    fn gate(&mut self) -> Result<Gate, UiError> {
        Ok(self.gate.clone())
    }

    fn trust(&mut self) -> Result<(), UiError> {
        self.gate = Gate::Open;
        self.status.trusted = true;
        Ok(())
    }

    fn refresh(&mut self) -> Result<bool, UiError> {
        if let Some(e) = &self.fail_refresh {
            return Err(e.clone());
        }
        Ok(std::mem::take(&mut self.dirty))
    }

    fn snapshot(&mut self) -> Result<Snapshot, UiError> {
        if let Some(e) = &self.fail_snapshot {
            return Err(e.clone());
        }
        let mut tickets: Vec<(usize, crate::model::TicketSummary)> = self
            .tickets
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let mut s = t.summary.clone();
                s.conflicts = t.conflicts.len();
                s.asks = self
                    .asks
                    .iter()
                    .filter(|a| a.answer.is_none() && a.ticket.as_deref() == Some(&s.id))
                    .count();
                s.holder = t.claim.as_ref().map(|c| c.holder.clone());
                s.category = self.settings.category(&s.status);
                (i, s)
            })
            .collect();
        tickets.sort_by_key(|(i, s)| (s.priority.map_or(5, i64::from), *i));
        let mut asks: Vec<AskInfo> = self
            .asks
            .iter()
            .filter(|a| a.answer.is_none())
            .cloned()
            .collect();
        asks.sort_by(|a, b| (a.hlc, &a.id).cmp(&(b.hlc, &b.id)));
        // Sorted by ID, as the core's inbox sorts them.
        let mut conflicts: Vec<crate::model::ConflictInfo> = self
            .tickets
            .iter()
            .flat_map(|t| t.conflicts.iter())
            .filter(|c| c.kind != ConflictKind::Claim)
            .cloned()
            .collect();
        conflicts.sort_by(|a, b| a.id.cmp(&b.id));
        let review = tickets
            .iter()
            .filter(|(_, s)| s.category == matyan_core::query::Category::Review && !s.deleted)
            .map(|(_, s)| s.id.clone())
            .collect();
        Ok(Snapshot {
            project: self.project.clone(),
            me: self.me.clone(),
            settings: self.settings.clone(),
            tickets: tickets.into_iter().map(|(_, s)| s).collect(),
            inbox: InboxData {
                asks,
                conflicts,
                review,
            },
            status: self.status.clone(),
        })
    }

    fn ticket(&mut self, id: &str) -> Result<TicketDetail, UiError> {
        if let Some(e) = &self.fail_ticket {
            return Err(e.clone());
        }
        let mut t = self
            .tickets
            .iter()
            .find(|t| t.summary.id == id)
            .cloned()
            .ok_or_else(|| UiError::new("E_NOT_FOUND", format!("no ticket {id}")))?;
        t.asks = self
            .asks
            .iter()
            .filter(|a| a.ticket.as_deref() == Some(id))
            .cloned()
            .collect();
        t.summary.conflicts = t.conflicts.len();
        Ok(t)
    }

    fn search(&mut self, words: &str) -> Result<Vec<String>, UiError> {
        let words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
        Ok(self
            .tickets
            .iter()
            .filter(|t| {
                let hay = format!("{} {}", t.summary.title, t.description).to_lowercase();
                words.iter().all(|w| hay.contains(w))
            })
            .map(|t| t.summary.id.clone())
            .collect())
    }

    fn create(&mut self, ticket: NewTicket) -> Result<WriteReport, UiError> {
        self.fail()?;
        if let Some(s) = &ticket.status {
            self.check_status(s)?;
        }
        self.writes.push(Write::Create(ticket.clone()));
        self.created += 1;
        let id = format!("{}-new{}", self.project.prefix, self.created);
        let hlc = self.tick();
        let status = ticket
            .status
            .clone()
            .unwrap_or_else(|| self.settings.default_status.clone());
        let mut d = TicketDetail::default();
        d.summary.id = id.clone();
        d.summary.updated = Some(hlc);
        d.summary.updated_by = Some(self.me.clone());
        d.description = ticket.description.clone().unwrap_or_default();
        d.summary.labels = ticket.labels.clone();
        self.tickets.push(d);
        let idx = self.tickets.len() - 1;
        self.set(idx, "title", Value::String(ticket.title.clone()), hlc);
        self.set(idx, "status", Value::String(status), hlc);
        if let Some(p) = ticket.priority {
            self.set(idx, "priority", Value::from(p), hlc);
        }
        if let Some(t) = &ticket.ticket_type {
            self.set(idx, "type", Value::String(t.clone()), hlc);
        }
        Ok(WriteReport {
            change: Some(format!("{:032x}", self.created)),
            ticket: Some(id.clone()),
            lines: vec![format!("created {id}")],
            skipped: Vec::new(),
        })
    }

    fn update(&mut self, u: TicketUpdate) -> Result<WriteReport, UiError> {
        self.fail()?;
        let idx = self
            .tickets
            .iter()
            .position(|t| t.summary.id == u.id)
            .ok_or_else(|| UiError::new("E_NOT_FOUND", format!("no ticket {}", u.id)))?;
        if let Some(s) = &u.status {
            self.check_status(s)?;
        }
        self.writes.push(Write::Update(u.clone()));
        let hlc = self.tick();
        let mut lines = Vec::new();
        let mut skipped = Vec::new();
        // Resolutions first: they name the conflicts as the human saw them.
        for r in &u.resolutions {
            let t = &mut self.tickets[idx];
            let Some(pos) = t.conflicts.iter().position(|c| c.id == r.conflict) else {
                skipped.push(format!("{} already resolved", r.conflict));
                continue;
            };
            let c = t.conflicts.remove(pos);
            if let ResolveChoice::Pick(l) = r.choice {
                let i = (l as u8 - b'a') as usize;
                if let Some(x) = c.candidates.get(i) {
                    match c.kind {
                        ConflictKind::Field => {
                            if let (Some(f), Some(v)) = (&c.field, &x.value) {
                                let (f, v) = (f.clone(), v.clone());
                                self.set(idx, &f, v, hlc);
                            }
                        }
                        ConflictKind::Desc => {
                            if let Some(text) = &x.text {
                                self.tickets[idx].description = text.clone();
                            }
                        }
                        ConflictKind::Delete => {
                            self.set(idx, "deleted", Value::Bool(x.deletes), hlc);
                        }
                        _ => {}
                    }
                }
            }
            lines.push(format!("resolved {} ({:?})", c.id, r.choice));
        }
        let set = |me: &mut Self, f: &str, v: Value| me.set(idx, f, v, hlc);
        if let Some(t) = &u.title {
            set(self, "title", Value::String(t.clone()));
        }
        if let Some(s) = &u.status {
            set(self, "status", Value::String(s.clone()));
        }
        if let Some(p) = u.priority {
            set(self, "priority", Value::from(p));
        }
        if let Some(a) = &u.assignee {
            set(
                self,
                "assignee",
                a.clone().map_or(Value::Null, Value::String),
            );
        }
        if let Some(t) = &u.ticket_type {
            set(self, "type", Value::String(t.clone()));
        }
        if let Some(d) = u.deleted {
            set(self, "deleted", Value::Bool(d));
        }
        for (k, v) in &u.fields {
            set(self, k, v.clone());
        }
        let me = self.me.clone();
        let t = &mut self.tickets[idx];
        apply_set(&mut t.summary.labels, &u.labels);
        let mut deps: Vec<String> = t.deps.iter().map(|d| d.id.clone()).collect();
        apply_set(&mut deps, &u.deps);
        let known: BTreeSet<String> = deps.iter().cloned().collect();
        t.deps.retain(|d| known.contains(&d.id));
        for d in deps {
            if !t.deps.iter().any(|x| x.id == d) {
                t.deps.push(crate::model::DepInfo {
                    id: d,
                    status: None,
                });
            }
        }
        apply_set(&mut t.links, &u.links);
        if !u.deps.is_empty() {
            t.conflicts.retain(|c| c.kind != ConflictKind::Cycle);
        }
        if let Some(d) = &u.description {
            t.description = d.text.clone();
            t.description_head = Some(format!("{:032x}", hlc.wall_ms));
            t.conflicts.retain(|c| c.kind != ConflictKind::Desc);
        }
        if let Some(body) = &u.comment {
            t.notes.push(NoteInfo {
                id: format!("{:032x}/0", hlc.wall_ms),
                hlc,
                actor: me.clone(),
                kind: "comment".into(),
                body: body.clone(),
            });
        }
        if u.release_force {
            t.claim = None;
        }
        t.summary.updated = Some(hlc);
        t.summary.updated_by = Some(me);
        lines.insert(0, format!("updated {}", u.id));
        Ok(WriteReport {
            change: Some(format!("{:032x}", hlc.wall_ms)),
            ticket: Some(u.id),
            lines,
            skipped,
        })
    }

    fn claim(&mut self, id: &str, takeover: bool) -> Result<WriteReport, UiError> {
        self.fail()?;
        self.writes.push(Write::Claim {
            id: id.into(),
            takeover,
        });
        let me = self.me.clone();
        let ends = self.clock.wall_ms + self.lease_ms;
        let t = self
            .ticket_mut(id)
            .ok_or_else(|| UiError::new("E_NOT_FOUND", id.to_string()))?;
        if let Some(c) = &t.claim
            && c.holder != me
            && !takeover
        {
            return Err(UiError::new("E_CLAIMED", format!("held by {}", c.holder)));
        }
        t.claim = Some(ClaimInfo {
            holder: me,
            lease_ends_ms: ends,
        });
        Ok(WriteReport {
            change: Some("c".repeat(32)),
            ticket: Some(id.into()),
            lines: vec![format!("claimed {id}")],
            skipped: Vec::new(),
        })
    }

    fn release(&mut self, id: &str) -> Result<WriteReport, UiError> {
        self.fail()?;
        self.writes.push(Write::Release(id.into()));
        if let Some(t) = self.ticket_mut(id) {
            t.claim = None;
        }
        Ok(WriteReport {
            change: Some("r".repeat(32)),
            ticket: Some(id.into()),
            lines: vec![format!("released {id}")],
            skipped: Vec::new(),
        })
    }

    fn answer(&mut self, ask: &str, text: &str) -> Result<WriteReport, UiError> {
        self.fail()?;
        self.writes.push(Write::Answer {
            ask: ask.into(),
            text: text.into(),
        });
        let hlc = self.tick();
        let me = self.me.clone();
        let a = self
            .asks
            .iter_mut()
            .find(|a| a.id == ask)
            .ok_or_else(|| UiError::new("E_NOT_FOUND", ask.to_string()))?;
        a.answer = Some(AnswerInfo {
            text: text.into(),
            actor: me,
            hlc,
        });
        Ok(WriteReport {
            change: Some("a".repeat(32)),
            ticket: None,
            lines: vec![format!("answered {}: {text}", crate::text::short_ask(ask))],
            skipped: Vec::new(),
        })
    }

    fn view_text(&mut self, id: &str) -> Result<String, UiError> {
        let t = self.ticket(id)?;
        Ok(format!(
            "# {}\n\nstatus: {}\n\n{}",
            t.summary.title, t.summary.status, t.description
        ))
    }

    fn apply_view_text(
        &mut self,
        id: &str,
        original: &str,
        edited: &str,
    ) -> Result<WriteReport, UiError> {
        self.fail()?;
        self.writes.push(Write::View {
            id: id.into(),
            original: original.into(),
            edited: edited.into(),
        });
        Ok(WriteReport {
            change: Some("v".repeat(32)),
            ticket: Some(id.into()),
            lines: vec![format!("updated {id} from the view")],
            skipped: Vec::new(),
        })
    }

    fn sync_job(&mut self) -> Result<SyncJob, UiError> {
        let result = self.sync_result.clone();
        let steps = self.sync_steps.clone();
        Ok(SyncJob::new(move |progress| {
            for s in &steps {
                progress(s);
            }
            result
        }))
    }

    fn projects(&mut self) -> Result<Vec<KnownProject>, UiError> {
        Ok(self.projects.clone())
    }

    fn switch_project(&mut self, manifest: &str) -> Result<(), UiError> {
        self.switched.push(manifest.into());
        for p in &mut self.projects {
            p.current = p.manifest == manifest;
        }
        Ok(())
    }
}
