//! Hand-edited views turned into changes (format.md section 12, runtime.md section 15,
//! mcp.md section 3.8).
//!
//! Before each operation, under `views.lock` (skipped when busy): every view is stat-ed and
//! compared with `.generated.json`; only those whose size or mtime differ are hashed. A view
//! whose hash matches neither recorded hash and that is at least 1 second old is a hand edit.
//! Its difference from the recorded generated values becomes one write by this engine's actor
//! with `"via": "view"`: `set` for scalars, `add`/`remove` for set differences, `desc` with
//! `base` = the recorded head. A scalar that also changed in the state since generation is not
//! written (the stale-view rule); a human-only or unknown status is not applied. The view is
//! then regenerated. Untrusted projects keep their edits until they are trusted.

use std::collections::BTreeSet;

use matyan_core::ActorKind;
use matyan_core::canonical::sha256_hex;
use matyan_store::Lock;
use matyan_store::lock::LockOptions;
use serde::Serialize;
use serde_json::Value;

use crate::clock::system_now_ms;
use crate::error::Result;
use crate::open::Engine;
use crate::ops::{DescriptionEdit, SetEdit, UpdateRequest};
use crate::settings::ProjectSettings;
use crate::views::{self, Generated, ViewRecord, stat, view_path};

/// What happened to (part of) a hand-edited view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewReportKind {
    /// The edit was written as a change.
    Ingested,
    /// A field was not applied (`view_rejected`): a human-only or unknown status, an invalid
    /// value, a stale field, or a write the rules refused.
    Rejected,
    /// An edit of a read-only part, ignored.
    Ignored,
    /// The view doesn't parse; it is left alone until it does.
    Unparsable,
}

/// One report about a view, for notices (`view_rejected`) and warnings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ViewReport {
    pub ticket: String,
    pub kind: ViewReportKind,
    pub field: Option<String>,
    pub value: Option<String>,
    pub reason: String,
}

impl ViewReport {
    /// The text of the warning this report raises, for the warning's `message`: the notice
    /// line is `! <kind> <subject>: <message>` (mcp.md 4.5), so for `view_rejected` it leaves
    /// out the kind and the ticket that [`ViewReport::message`] starts with.
    pub(crate) fn warning_text(&self) -> String {
        match self.kind {
            ViewReportKind::Rejected => match self.value.as_deref() {
                Some(v) => format!(
                    "{} {v} not applied ({})",
                    self.field.as_deref().unwrap_or("edit"),
                    self.reason
                ),
                None => format!(
                    "{} not applied ({})",
                    self.field.as_deref().unwrap_or("edit"),
                    self.reason
                ),
            },
            _ => self.message(),
        }
    }

    /// The `view_rejected` notice line of mcp.md 4.5 (without the `! ` prefix), or a warning.
    pub fn message(&self) -> String {
        match self.kind {
            ViewReportKind::Rejected => format!(
                "view_rejected {}: {} {} not applied ({})",
                self.ticket,
                self.field.as_deref().unwrap_or("edit"),
                self.value.as_deref().unwrap_or(""),
                self.reason
            ),
            ViewReportKind::Unparsable => format!(
                "view {}.md could not be parsed: {}; fix it or delete it to regenerate",
                self.ticket, self.reason
            ),
            ViewReportKind::Ignored => format!(
                "view {}.md: {} is read-only; the edit was ignored",
                self.ticket,
                self.field.as_deref().unwrap_or("that part")
            ),
            ViewReportKind::Ingested => format!("view {}.md: {}", self.ticket, self.reason),
        }
    }
}

fn opt_str(v: &Option<String>) -> String {
    v.clone().unwrap_or_else(|| "null".into())
}

impl Engine {
    /// Only the hand-edit check of this worktree's views (runtime.md section 15), which every
    /// operation already runs as step 2 of its flow. It exists so `benches/costs.rs` can time
    /// the check alone; clients don't need it.
    #[doc(hidden)]
    pub fn check_view_edits(&mut self) {
        self.ingest_view_edits();
    }

    /// Step 2 of the per-operation flow. Problems become warnings and reports, never errors.
    pub(crate) fn ingest_view_edits(&mut self) {
        if let Err(e) = self.ingest_view_edits_inner() {
            self.warn(
                "views",
                None,
                format!("hand-edited views not ingested: {e}"),
            );
        }
    }

    fn ingest_view_edits_inner(&mut self) -> Result<()> {
        if !self.trusted || !self.blocked.is_empty() {
            return Ok(());
        }
        let dir = self.locs.views_dir.clone();
        if !dir.join(views::GENERATED_FILE).exists() {
            return Ok(());
        }
        let Some(_lock) = Lock::try_acquire(
            &self.locs.views_lock_path(),
            &LockOptions::with_timeout(std::time::Duration::ZERO),
        )?
        else {
            return Ok(());
        };
        let mut generated = Generated::load(&dir);
        let now = system_now_ms();
        let mut changed = false;
        let mut refreshed = false;
        let mut accepted = Vec::new();
        let records: Vec<(String, ViewRecord)> = generated
            .views
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (id, rec) in records {
            let path = view_path(&dir, &id);
            let Some((size, mtime)) = stat(&path) else {
                continue; // a deleted view is regenerated
            };
            if size == rec.size && mtime == rec.mtime_ns {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let hash = sha256_hex(&bytes);
            if hash == rec.hash || Some(&hash) == rec.prev.as_ref() {
                if let Some(r) = generated.views.get_mut(&id) {
                    r.size = size;
                    r.mtime_ns = mtime;
                    changed = true;
                }
                continue;
            }
            let mtime_ms = (mtime / 1_000_000).max(0) as u64;
            if now.saturating_sub(mtime_ms) < 1000 {
                continue; // maybe a half-saved editor write; next time
            }
            let parsed = match String::from_utf8(bytes) {
                Ok(text) => views::parse(&text),
                Err(_) => Err("it is not UTF-8".to_string()),
            };
            let parsed = match parsed {
                Ok(p) => p,
                Err(why) => {
                    let r = ViewReport {
                        ticket: id.clone(),
                        kind: ViewReportKind::Unparsable,
                        field: None,
                        value: None,
                        reason: why,
                    };
                    self.warn("view", Some(id.clone()), r.message());
                    self.view_reports.push(r);
                    continue;
                }
            };
            if !refreshed {
                // The stale-view rule compares with the state now: changes that reached the
                // data dir since the last refresh (a pull, another replica's files) count.
                self.refresh()?;
                refreshed = true;
            }
            let reports = self.apply_view_edit(&id, &rec, &parsed, true)?;
            for r in reports {
                if r.kind != ViewReportKind::Ingested {
                    self.warn("view_rejected", Some(id.clone()), r.warning_text());
                }
                self.view_reports.push(r);
            }
            if let Some(r) = generated.views.get_mut(&id) {
                r.prev = Some(r.hash.clone());
                r.hash = hash;
                r.size = size;
                r.mtime_ns = mtime;
            }
            accepted.push(id);
            changed = true;
        }
        if changed {
            generated.save(&dir)?;
        }
        if !accepted.is_empty() {
            // Regenerate the accepted views now, while `views.lock` is held.
            let mut generated = Generated::load(&dir);
            let mut report = views::ViewsReport::default();
            let now = self.clock.now_ms();
            let mut pending = Vec::new();
            for id in &accepted {
                if let Ok(t) = matyan_core::TicketId::parse(id) {
                    crate::views::regenerate_one(
                        &self.index,
                        &dir,
                        &t,
                        now,
                        self.lease_rule,
                        &mut generated,
                        &mut report,
                        &mut pending,
                    )?;
                }
            }
            crate::views::write_pending(&dir, &mut generated, pending)?;
            generated.save(&dir)?;
        }
        Ok(())
    }

    /// Writes the difference between a parsed view and its record as one change.
    fn apply_view_edit(
        &mut self,
        id: &str,
        rec: &ViewRecord,
        parsed: &views::ParsedView,
        via_view: bool,
    ) -> Result<Vec<ViewReport>> {
        let mut reports = Vec::new();
        let tid = match matyan_core::TicketId::parse(id) {
            Ok(t) => t,
            Err(_) => return Ok(reports),
        };
        let Some(state) = self.index.get_ticket(&tid)? else {
            return Ok(reports);
        };
        let cur = views::view_values(&state);
        let settings = ProjectSettings::from_project(&self.index.get_project()?);
        let agent = self.actor.kind == ActorKind::Agent;
        let p = &parsed.values;
        // An editor buffer opened before the view was last regenerated, then saved over it,
        // holds an older generation: its `updated` line names a change older than the record's.
        // It is compared with the values of its own generation (the fold up to that change), so
        // that what changed since is neither reverted (scalars, the description) nor removed or
        // re-added (sets) by values the human never edited.
        let older = self.older_generation(&tid, &parsed.ro.updated, &rec.ro.updated)?;
        let older_values = older.as_ref().map(views::view_values);
        let g = older_values.as_ref().unwrap_or(&rec.values);
        let head = match &older {
            Some(then) => then.description.head.as_ref().map(|h| h.to_string()),
            None => rec.head.clone(),
        };
        let mut req = UpdateRequest {
            id: id.to_string(),
            ..UpdateRequest::default()
        };
        let mut reject = |field: &str, value: String, reason: &str| {
            reports.push(ViewReport {
                ticket: id.to_string(),
                kind: ViewReportKind::Rejected,
                field: Some(field.into()),
                value: Some(value),
                reason: reason.into(),
            })
        };
        const STALE: &str = "it also changed since the view was generated";
        // A scalar the view sets to the value the ticket has now needs no write (and isn't
        // stale: both sides agree).
        if p.title != g.title && p.title != cur.title {
            if cur.title != g.title {
                reject("title", p.title.clone(), STALE);
            } else if p.title.is_empty()
                || p.title.chars().count() > 200
                || p.title.contains(['\n', '\r'])
            {
                reject("title", p.title.clone(), "a title is 1 to 200 characters");
            } else {
                req.title = Some(p.title.clone());
            }
        }
        if p.status != g.status && p.status != cur.status {
            match &p.status {
                _ if cur.status != g.status => reject("status", opt_str(&p.status), STALE),
                None => reject("status", "null".into(), "a status can't be cleared"),
                Some(s) if !settings.is_known_status(s) => reject(
                    "status",
                    s.clone(),
                    &format!(
                        "unknown status; statuses: {}",
                        crate::settings::status_names(&settings)
                    ),
                ),
                Some(s) if agent && settings.is_human_only(s) => {
                    reject("status", s.clone(), "only a human may set it")
                }
                Some(s) => req.status = Some(s.clone()),
            }
        }
        if p.priority != g.priority && p.priority != cur.priority {
            match p.priority {
                _ if cur.priority != g.priority => reject(
                    "priority",
                    p.priority.map_or("null".into(), |n| n.to_string()),
                    STALE,
                ),
                Some(n) if (0..=4).contains(&n) => req.priority = Some(n),
                other => reject(
                    "priority",
                    other.map_or("null".into(), |n| n.to_string()),
                    "priority is 0 to 4",
                ),
            }
        }
        if p.assignee != g.assignee && p.assignee != cur.assignee {
            if cur.assignee != g.assignee {
                reject("assignee", opt_str(&p.assignee), STALE);
            } else {
                req.assignee = Some(p.assignee.clone());
            }
        }
        if p.ticket_type != g.ticket_type && p.ticket_type != cur.ticket_type {
            match &p.ticket_type {
                _ if cur.ticket_type != g.ticket_type => {
                    reject("type", opt_str(&p.ticket_type), STALE)
                }
                Some(t) if matyan_core::ids::is_name(t) => req.ticket_type = Some(t.clone()),
                other => reject("type", opt_str(other), "a type is a name"),
            }
        }
        let diff = |new: &[String], old: &[String]| -> Vec<SetEdit> {
            let n: BTreeSet<&String> = new.iter().collect();
            let o: BTreeSet<&String> = old.iter().collect();
            let mut out: Vec<SetEdit> = n
                .difference(&o)
                .map(|v| SetEdit::Add((*v).clone()))
                .collect();
            out.extend(o.difference(&n).map(|v| SetEdit::Remove((*v).clone())));
            out
        };
        req.labels = diff(&p.labels, &g.labels);
        req.deps = diff(&p.deps, &g.deps);
        req.links = diff(&p.links, &g.links);
        if !views::same_description(&p.description, &g.description) {
            let base = head
                .as_deref()
                .and_then(|h| matyan_core::ChangeId::parse(h).ok());
            req.description = Some(DescriptionEdit::Replace {
                text: p.description.clone(),
                base: Some(base),
            });
        }
        let ro = &parsed.ro;
        for (field, a, b) in [
            ("id", &ro.id, &rec.ro.id),
            ("claim", &ro.claim, &rec.ro.claim),
            ("updated", &ro.updated, &rec.ro.updated),
            ("notes", &ro.notes, &rec.ro.notes),
        ] {
            // An older generation's read-only lines differ from the record's by nature.
            if a != b && (older.is_none() || field == "id") {
                reports.push(ViewReport {
                    ticket: id.to_string(),
                    kind: ViewReportKind::Ignored,
                    field: Some(field.into()),
                    value: None,
                    reason: "read-only".into(),
                });
            }
        }
        for k in &parsed.unknown_keys {
            reports.push(ViewReport {
                ticket: id.to_string(),
                kind: ViewReportKind::Ignored,
                field: Some(k.clone()),
                value: None,
                reason: "not a view field".into(),
            });
        }
        let nothing = req.title.is_none()
            && req.status.is_none()
            && req.priority.is_none()
            && req.assignee.is_none()
            && req.ticket_type.is_none()
            && req.labels.is_empty()
            && req.deps.is_empty()
            && req.links.is_empty()
            && req.description.is_none();
        if nothing {
            return Ok(reports);
        }
        let saved = self.actor.clone();
        if via_view {
            self.actor
                .extra
                .insert("via".into(), Value::String("view".into()));
        }
        let r = self.update(&req);
        self.actor = saved;
        match r {
            Ok(u) => reports.push(ViewReport {
                ticket: id.to_string(),
                kind: ViewReportKind::Ingested,
                field: None,
                value: None,
                reason: if u.write.items.is_empty() {
                    "no change".into()
                } else {
                    format!("ingested: {}", u.write.items.join("; "))
                },
            }),
            Err(e) => reports.push(ViewReport {
                ticket: id.to_string(),
                kind: ViewReportKind::Rejected,
                field: None,
                value: None,
                reason: format!("{}: {}", e.code_str(), e.message),
            }),
        }
        Ok(reports)
    }

    /// The ticket as an older generation of its view showed it: the fold of the ticket's
    /// changes up to the one its `updated` line names. `None` if that line is the record's, or
    /// doesn't name a change of the ticket older than the record's (it was edited by hand).
    fn older_generation(
        &self,
        tid: &matyan_core::TicketId,
        updated: &str,
        recorded: &str,
    ) -> Result<Option<matyan_core::TicketState>> {
        if updated == recorded {
            return Ok(None);
        }
        let Ok(at) = updated.parse::<matyan_core::Hlc>() else {
            return Ok(None);
        };
        if recorded.parse::<matyan_core::Hlc>().is_ok_and(|r| at >= r) {
            return Ok(None);
        }
        let changes = self.index.changes_for_ticket(tid)?;
        if !changes.iter().any(|c| c.change.hlc == at) {
            return Ok(None);
        }
        let past: Vec<_> = changes.into_iter().filter(|c| c.change.hlc <= at).collect();
        Ok(Some(crate::fold::fold_ticket(tid, &past)))
    }
}

/// A ticket in the view format, for editing in an editor (`matyan update -e`, cli.md 6.6).
#[derive(Debug, Clone)]
pub struct EditBuffer {
    pub ticket: String,
    /// The text to put in the editor.
    pub text: String,
    record: ViewRecord,
}

impl Engine {
    /// The ticket as a view, to edit. The description base is the head now.
    pub fn edit_buffer(&mut self, id: &str) -> Result<EditBuffer> {
        self.op(|e| {
            let tid = e.resolve_ticket_now(id)?;
            let state = e
                .index
                .get_ticket(&tid)?
                .filter(|t| t.exists)
                .ok_or_else(|| crate::Error::not_found(format!("no ticket {tid}")))?;
            let summary = e.index.summary(&tid)?;
            let claim = summary.as_ref().and_then(|s| s.claim.as_ref());
            let now = e.clock.now_ms();
            let r = views::render(
                &state,
                claim.map(|c| c.until_ms(e.lease_rule)),
                claim.is_some_and(|c| c.is_active(now, e.lease_rule)),
            );
            Ok(EditBuffer {
                ticket: tid.to_string(),
                text: String::from_utf8(r.bytes).unwrap_or_default(),
                record: r.record,
            })
        })
    }

    /// Writes the edits made to an [`EditBuffer`] as one change. Fields that also changed in the
    /// state while the editor was open are not written; they come back as `Rejected` reports.
    /// An unparsable text is `E_ARG`.
    pub fn apply_edit_buffer(&mut self, buf: &EditBuffer, text: &str) -> Result<Vec<ViewReport>> {
        let parsed = views::parse(text)
            .map_err(|why| crate::Error::arg(format!("the edited ticket can't be read: {why}")))?;
        self.op(|e| e.apply_view_edit(&buf.ticket, &buf.record, &parsed, false))
    }
}
