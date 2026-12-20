//! The ticket detail screen (ui.md section 5).

use std::cell::Cell;
use std::collections::BTreeSet;

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::Style;
use serde_json::Value;

use crate::app::{App, EditPurpose, Screen};
use crate::backend::{TicketUpdate, UiBackend};
use crate::dialogs::{AnswerBox, Message, Overlay, Prompt, PromptPurpose, TextBox, TextPurpose};
use crate::draw::{self, style};
use crate::input::{LineInput, TextArea};
use crate::keys::{self, ch};
use crate::model::{AskInfo, NoteInfo, TicketDetail};
use crate::text;

/// The sections of the screen; `Tab` moves between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    Fields,
    Description,
    Asks,
    Notes,
}

#[derive(Debug, Clone)]
pub(crate) struct DetailState {
    pub id: String,
    pub detail: TicketDetail,
    pub focus: Section,
    pub desc_scroll: usize,
    /// The description's line count as last drawn, wrapped to the screen's width: the limit of
    /// `desc_scroll` (a long line wraps into many).
    pub desc_rows: Cell<usize>,
    /// The selected note; `None` follows the newest.
    pub note: Option<usize>,
    pub ask: usize,
    /// Fields someone else changed while this screen was open (shown with `*`).
    pub changed: BTreeSet<String>,
}

impl DetailState {
    pub fn new(detail: TicketDetail) -> Self {
        DetailState {
            id: detail.summary.id.clone(),
            detail,
            focus: Section::Description,
            desc_scroll: 0,
            desc_rows: Cell::new(0),
            note: None,
            ask: 0,
            changed: BTreeSet::new(),
        }
    }

    /// A refresh brought a new version of the ticket.
    pub fn update(&mut self, new: TicketDetail, me: &str, own: bool) {
        for (name, f) in &new.fields {
            let before = self.detail.fields.get(name).map(|x| &x.value);
            if before != Some(&f.value) && f.actor != me {
                self.changed.insert(name.clone());
            }
        }
        if !own {
            let old = &self.detail;
            if old.summary.labels != new.summary.labels {
                self.changed.insert("labels".into());
            }
            if old.deps != new.deps {
                self.changed.insert("deps".into());
            }
            if old.links != new.links {
                self.changed.insert("links".into());
            }
            if old.description != new.description {
                self.changed.insert("description".into());
            }
            if old.claim.as_ref().map(|c| &c.holder) != new.claim.as_ref().map(|c| &c.holder) {
                self.changed.insert("held".into());
            }
        }
        self.ask = self.ask.min(new.asks.len().saturating_sub(1));
        if let Some(n) = self.note {
            self.note = Some(n.min(new.notes.len().saturating_sub(1)));
        }
        self.detail = new;
    }

    fn sections(&self) -> Vec<Section> {
        let mut s = vec![Section::Fields, Section::Description];
        if !self.detail.asks.is_empty() {
            s.push(Section::Asks);
        }
        s.push(Section::Notes);
        s
    }
}

/// The value an update writes to a field, for the stale-write question.
pub(crate) fn new_value_of(u: &TicketUpdate, field: &str) -> Option<Value> {
    match field {
        "title" => u.title.clone().map(Value::String),
        "status" => u.status.clone().map(Value::String),
        "priority" => u.priority.map(Value::from),
        "assignee" => u
            .assignee
            .clone()
            .map(|a| a.map_or(Value::Null, Value::String)),
        "type" => u.ticket_type.clone().map(Value::String),
        "deleted" => u.deleted.map(Value::Bool),
        other => u.fields.get(other).cloned(),
    }
}

/// Parses a set edit: `+x -y` (changes), or a list that replaces the set (comma or space
/// separated). Returns the `+`/`-` changes against `current`.
pub(crate) fn parse_set_edit(input: &str, current: &[String]) -> Result<Vec<String>, String> {
    let tokens: Vec<&str> = input
        .split([',', ' '])
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect();
    let signed = tokens
        .iter()
        .filter(|t| t.starts_with('+') || t.starts_with('-'))
        .count();
    // An empty list replaces the set with nothing: it clears it.
    if !tokens.is_empty() && signed == tokens.len() {
        if let Some(bad) = tokens.iter().find(|t| t.len() < 2) {
            return Err(format!("{bad:?} names nothing"));
        }
        return Ok(tokens.iter().map(|t| t.to_string()).collect());
    }
    if signed > 0 {
        return Err("use either +x -y, or a list that replaces the set".into());
    }
    let wanted: BTreeSet<&str> = tokens.into_iter().collect();
    let have: BTreeSet<&str> = current.iter().map(String::as_str).collect();
    let mut out: Vec<String> = have.difference(&wanted).map(|x| format!("-{x}")).collect();
    out.extend(wanted.difference(&have).map(|x| format!("+{x}")));
    Ok(out)
}

impl<B: UiBackend> App<B> {
    fn detail_state(&self) -> Option<&DetailState> {
        match self.stack.last() {
            Some(Screen::Detail(d)) => Some(d),
            _ => None,
        }
    }

    fn detail_mut(&mut self) -> Option<&mut DetailState> {
        match self.stack.last_mut() {
            Some(Screen::Detail(d)) => Some(d),
            _ => None,
        }
    }

    pub(crate) fn detail_key(&mut self, k: &KeyEvent) -> bool {
        let Some(d) = self.detail_state() else {
            return false;
        };
        let id = d.id.clone();
        let detail = d.detail.clone();
        let focus = d.focus;
        if k.code == KeyCode::Tab || keys::back_tab(k) {
            let step: isize = if k.code == KeyCode::Tab { 1 } else { -1 };
            if let Some(d) = self.detail_mut() {
                let secs = d.sections();
                let i = secs.iter().position(|s| *s == d.focus).unwrap_or(0) as isize;
                d.focus = secs[(i + step).rem_euclid(secs.len() as isize) as usize];
            }
            return true;
        }
        let page = 10isize;
        let scroll = if keys::up(k) {
            Some(-1)
        } else if keys::down(k) {
            Some(1)
        } else if k.code == KeyCode::PageUp {
            Some(-page)
        } else if k.code == KeyCode::PageDown {
            Some(page)
        } else if ch(k) == Some('g') {
            Some(-(1 << 20))
        } else if ch(k) == Some('G') {
            Some(1 << 20)
        } else {
            None
        };
        if let Some(delta) = scroll {
            if let Some(d) = self.detail_mut() {
                match d.focus {
                    Section::Fields | Section::Description => {
                        let n = d.detail.description.lines().count().max(d.desc_rows.get());
                        d.desc_scroll = (d.desc_scroll as isize + delta)
                            .clamp(0, n.saturating_sub(1) as isize)
                            as usize;
                    }
                    Section::Asks => {
                        let n = d.detail.asks.len();
                        d.ask = (d.ask as isize + delta).clamp(0, n.saturating_sub(1) as isize)
                            as usize;
                    }
                    Section::Notes => {
                        let n = d.detail.notes.len();
                        let cur = d.note.unwrap_or(n.saturating_sub(1)) as isize;
                        d.note =
                            Some((cur + delta).clamp(0, n.saturating_sub(1) as isize) as usize);
                    }
                }
            }
            return true;
        }
        if k.code == KeyCode::Enter {
            match focus {
                Section::Notes => {
                    let n = detail.notes.len();
                    let i = self
                        .detail_state()
                        .and_then(|d| d.note)
                        .unwrap_or(n.saturating_sub(1));
                    if let Some(note) = detail.notes.get(i) {
                        self.overlay = Some(Overlay::Message(Message {
                            title: format!("{} {}", note.kind, text::short_note(&note.id)),
                            lines: text::wrap(&note.body, 72),
                        }));
                    }
                }
                Section::Asks => {
                    let i = self.detail_state().map_or(0, |d| d.ask);
                    if let Some(a) = detail.asks.get(i).cloned() {
                        self.open_answer(a);
                    }
                }
                _ => {}
            }
            return true;
        }
        match ch(k) {
            Some('e') => {
                if !self.refuse_read_only() {
                    let p = EditPurpose::Description {
                        ticket: id,
                        base: detail.description_head.clone(),
                        original: detail.description.clone(),
                    };
                    self.open_editor(detail.description.clone(), "md", p);
                }
            }
            Some('E') => {
                if !self.refuse_read_only() {
                    match self.backend.view_text(&id) {
                        Ok(t) => {
                            let p = EditPurpose::View {
                                ticket: id,
                                original: t.clone(),
                            };
                            self.open_editor(t, "md", p);
                        }
                        Err(e) => self.show_error(e),
                    }
                }
            }
            Some('t') => self.field_prompt(&id, "Title", "title", detail.summary.title.clone()),
            Some('a') => self.field_prompt(
                &id,
                "Assignee (empty clears it)",
                "assignee",
                detail.summary.assignee.clone().unwrap_or_default(),
            ),
            Some('l') => self.set_prompt(
                &id,
                "Labels: +x -y, or a comma-separated list that replaces them",
                PromptPurpose::Labels,
                &detail.summary.labels,
            ),
            Some('d') => self.set_prompt(
                &id,
                "Dependencies: +<id> -<id>",
                PromptPurpose::Deps,
                &detail.deps.iter().map(|d| d.id.clone()).collect::<Vec<_>>(),
            ),
            Some('L') => self.set_prompt(
                &id,
                "Links: +kind:target -kind:target",
                PromptPurpose::Links,
                &detail.links,
            ),
            Some('c') => {
                if !self.refuse_read_only() {
                    self.overlay = Some(Overlay::TextBox(TextBox {
                        title: format!("Comment on {id}"),
                        area: TextArea::new(""),
                        purpose: TextPurpose::Comment(id),
                    }));
                }
            }
            Some('m') => self.open_move_menu(&id),
            Some('[') => self.step_status(&id, -1),
            Some(']') => self.step_status(&id, 1),
            Some('p') => {
                if !self.refuse_read_only() {
                    self.overlay = Some(Overlay::Priority { ticket: id });
                }
            }
            Some('C') => self.claim_or_release(&id),
            Some('R') => {
                if detail.conflicts.is_empty() {
                    self.say(format!("no unresolved conflicts on {id}"));
                } else {
                    let first = detail.conflicts.first().map(|c| c.id.clone());
                    self.stack
                        .push(Screen::Review(crate::review::ReviewState::new(
                            detail,
                            first.as_deref(),
                        )));
                }
            }
            Some('D') => self.confirm_delete(&id),
            Some('U') => {
                if !detail.summary.deleted {
                    self.say(format!("{id} is not deleted"));
                } else {
                    let mut u = TicketUpdate::new(id);
                    u.deleted = Some(false);
                    self.write_update(u);
                }
            }
            Some('y') => {
                self.clipboard = Some(id.clone());
                self.say(format!("copied {id}"));
            }
            _ => return false,
        }
        true
    }

    /// A one-line prompt for a field, filled in with the value on screen.
    fn field_prompt(&mut self, id: &str, title: &str, field: &str, current: String) {
        if self.refuse_read_only() {
            return;
        }
        let seen = self
            .detail_state()
            .and_then(|d| d.detail.field(field).cloned())
            .unwrap_or(Value::Null);
        self.overlay = Some(Overlay::Prompt(Prompt {
            title: format!("{id}: {}", title.split(' ').next().unwrap_or(title)),
            label: title.to_string(),
            input: LineInput::new(&current),
            purpose: PromptPurpose::Field {
                ticket: id.to_string(),
                field: field.to_string(),
                seen,
            },
        }));
    }

    /// A one-line prompt for a set, filled in with the elements on screen, which it remembers.
    fn set_prompt(
        &mut self,
        id: &str,
        label: &str,
        purpose: fn(String, Vec<String>) -> PromptPurpose,
        current: &[String],
    ) {
        if self.refuse_read_only() {
            return;
        }
        self.overlay = Some(Overlay::Prompt(Prompt {
            title: format!("{id}: {}", label.split(':').next().unwrap_or(label)),
            label: label.to_string(),
            input: LineInput::new(&current.join(", ")),
            purpose: purpose(id.to_string(), current.to_vec()),
        }));
    }

    /// The answer box for an ask (ui.md section 7).
    pub(crate) fn open_answer(&mut self, ask: AskInfo) {
        if self.refuse_read_only() {
            return;
        }
        let cursor = if ask.options.is_empty() { 0 } else { 1 };
        self.overlay = Some(Overlay::Answer(AnswerBox { ask, cursor }));
    }
}

// ------------------------------------------------------------------ rendering

fn field_label(name: &str, changed: &BTreeSet<String>, key: &str) -> String {
    if changed.contains(key) {
        format!("{name}*")
    } else {
        name.to_string()
    }
}

/// The field lines of the upper part.
fn field_lines<B: UiBackend>(app: &App<B>, d: &DetailState, w: usize) -> Vec<(String, Style)> {
    let t = &d.detail.summary;
    let det = &d.detail;
    let ch = &d.changed;
    let mut out = Vec::new();
    let mut title = text::clean(&t.title);
    if t.deleted {
        title.push_str("  (deleted; U restores it)");
    }
    out.push((title, style::bold()));
    let prio = t.priority.map_or("-".to_string(), |p| format!("p{p}"));
    out.push((
        format!(
            "{}{}{}{}{}{}",
            text::pad_min(&field_label("status", ch, "status"), 9),
            text::pad_min(&format!("{} ({})", t.status, t.category), 25),
            text::pad_min(&field_label("priority", ch, "priority"), 10),
            text::pad_min(&prio, 10),
            text::pad_min(&field_label("type", ch, "type"), 6),
            t.ticket_type.as_deref().unwrap_or("-"),
        ),
        Style::default(),
    ));
    let held = match &det.claim {
        Some(c) => format!(
            "{}, lease {} left",
            c.holder,
            text::duration(c.lease_ends_ms.saturating_sub(app.now_ms))
        ),
        None => "-".into(),
    };
    out.push((
        format!(
            "{}{held}",
            text::pad_min(&field_label("held by", ch, "held"), 9)
        ),
        Style::default(),
    ));
    if let Some(a) = &t.assignee {
        out.push((
            format!(
                "{}{a}",
                text::pad_min(&field_label("assignee", ch, "assignee"), 9)
            ),
            Style::default(),
        ));
    }
    let labels = if t.labels.is_empty() {
        "-".to_string()
    } else {
        t.labels.join(", ")
    };
    let deps = if det.deps.is_empty() {
        "-".to_string()
    } else {
        det.deps
            .iter()
            .map(|d| format!("{} ({})", d.id, d.status.as_deref().unwrap_or("missing")))
            .collect::<Vec<_>>()
            .join(", ")
    };
    out.push((
        format!(
            "{}{}{}{deps}",
            text::pad_min(&field_label("labels", ch, "labels"), 9),
            text::pad_min(&labels, 25),
            text::pad_min(&field_label("deps", ch, "deps"), 10),
        ),
        Style::default(),
    ));
    let links = if det.links.is_empty() {
        "-".to_string()
    } else {
        det.links.join(", ")
    };
    out.push((
        format!(
            "{}{links}",
            text::pad_min(&field_label("links", ch, "links"), 9)
        ),
        Style::default(),
    ));
    let known = ["title", "status", "priority", "assignee", "type", "deleted"];
    let extra: Vec<String> = det
        .fields
        .iter()
        .filter(|(k, _)| !known.contains(&k.as_str()))
        .map(|(k, f)| format!("{k}={}", text::value(&f.value)))
        .chain(
            det.extra_sets
                .iter()
                .map(|(k, v)| format!("{k}={}", v.join(","))),
        )
        .collect();
    if !extra.is_empty() {
        out.push((format!("fields   {}", extra.join(", ")), Style::default()));
    }
    if let (Some(h), Some(by)) = (&t.updated, &t.updated_by) {
        out.push((
            format!("updated  {} by {by}", text::date_time(h.wall_ms, app.tz)),
            Style::default(),
        ));
    }
    if !det.conflicts.is_empty() {
        let mut names: Vec<String> = Vec::new();
        for c in &det.conflicts {
            let n = crate::review::row_name(c);
            if !names.contains(&n) {
                names.push(n);
            }
        }
        let left = format!(
            "! {}: {}",
            text::count(det.conflicts.len(), "conflict", "conflicts"),
            names.join(", ")
        );
        out.push((
            format!("{}R review conflicts", text::pad_min(&left, 44)),
            style::marker(),
        ));
    }
    let _ = w;
    out
}

fn note_lines(n: &NoteInfo, tz: i32, w: usize) -> Vec<String> {
    let head = format!(
        "{}  {}  {}",
        text::month_day_time(n.hlc.wall_ms, tz),
        n.actor,
        n.kind
    );
    if n.kind == "revision" {
        return vec![format!("{head} (folded; Enter opens it)")];
    }
    let mut out = vec![head];
    out.extend(
        text::wrap(&n.body, w.saturating_sub(2))
            .into_iter()
            .map(|l| format!("  {l}")),
    );
    out
}

fn ask_lines(a: &AskInfo, tz: i32, w: usize) -> Vec<String> {
    let mut head = format!(
        "{}  {}  {}",
        text::short_ask(&a.id),
        a.actor,
        text::month_day_time(a.hlc.wall_ms, tz)
    );
    if a.answer.is_none() {
        head.push_str("  unanswered");
    }
    let mut out = vec![head];
    out.extend(
        text::wrap(&a.question, w.saturating_sub(2))
            .into_iter()
            .map(|l| format!("  {l}")),
    );
    if let Some(ans) = &a.answer {
        out.push(format!(
            "  answer by {}: {}",
            ans.actor,
            text::clean(&ans.text)
        ));
    }
    out
}

/// Splits `avail` rows between sections that need `needs` rows: each gets what it needs if
/// everything fits (the rest goes to the last); otherwise a fair share, at least one row.
fn split_rows(avail: usize, needs: &[usize]) -> Vec<usize> {
    let total: usize = needs.iter().sum();
    let n = needs.len();
    if n == 0 {
        return Vec::new();
    }
    if total <= avail {
        let mut out = needs.to_vec();
        out[n - 1] += avail - total;
        return out;
    }
    let mut out = vec![0; n];
    let mut left = avail;
    // Fair shares, smallest needs first.
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| needs[i]);
    for (k, &i) in order.iter().enumerate() {
        let share = left / (n - k);
        let give = needs[i].min(share.max(usize::from(left > 0)));
        out[i] = give;
        left -= give;
    }
    out
}

pub(crate) fn render<B: UiBackend>(app: &App<B>, d: &DetailState, buf: &mut Buffer, area: Rect) {
    if area.height < 3 || area.width < 10 {
        return;
    }
    let tw = usize::from(area.width - 4); // text width
    let fields = field_lines(app, d, tw);
    let desc: Vec<String> = if d.detail.description.is_empty() {
        vec!["(no description; e writes one)".into()]
    } else {
        text::wrap(&d.detail.description, tw)
    };
    d.desc_rows.set(desc.len());
    let asks: Vec<(usize, String)> = d
        .detail
        .asks
        .iter()
        .enumerate()
        .flat_map(|(i, a)| ask_lines(a, app.tz, tw).into_iter().map(move |l| (i, l)))
        .collect();
    let notes: Vec<(usize, String)> = d
        .detail
        .notes
        .iter()
        .enumerate()
        .flat_map(|(i, n)| note_lines(n, app.tz, tw).into_iter().map(move |l| (i, l)))
        .collect();
    let mut secs: Vec<(Section, String)> = vec![(Section::Description, "Description".into())];
    if !asks.is_empty() {
        secs.push((Section::Asks, format!("Asks ({})", d.detail.asks.len())));
    }
    secs.push((
        Section::Notes,
        format!("Notes ({}, newest last)", d.detail.notes.len()),
    ));
    let fixed = 2 + fields.len() + secs.len();
    let avail = usize::from(area.height).saturating_sub(fixed);
    let needs: Vec<usize> = secs
        .iter()
        .map(|(s, _)| match s {
            Section::Description => desc.len(),
            Section::Asks => asks.len(),
            _ => notes.len().max(1),
        })
        .collect();
    let heights = split_rows(avail, &needs);

    let x = area.x;
    let w = area.width;
    let mut y = area.y;
    let bottom = area.bottom();
    draw::vline(buf, x, area.y + 1, bottom - 1);
    draw::vline(buf, x + w - 1, area.y + 1, bottom - 1);
    draw::hline(buf, x, y, w, "┌", "┐", "┬", &[], None);
    y += 1;
    let fstyle = if d.focus == Section::Fields {
        style::bold()
    } else {
        Style::default()
    };
    for (l, st) in &fields {
        if y >= bottom - 1 {
            break;
        }
        draw::put(buf, x + 2, y, l, w - 3, st.patch(fstyle));
        y += 1;
    }
    for ((sec, title), h) in secs.iter().zip(heights) {
        if y >= bottom - 1 {
            break;
        }
        draw::hline(buf, x, y, w, "├", "┤", "┼", &[], None);
        let tstyle = if d.focus == *sec {
            style::selected()
        } else {
            style::title()
        };
        draw::put(
            buf,
            x + 3,
            y,
            &format!(" {title} "),
            w.saturating_sub(5),
            tstyle,
        );
        y += 1;
        let section_end = (y + h as u16).min(bottom - 1);
        let rows: Vec<(String, bool)> = match sec {
            Section::Description => {
                let start = d.desc_scroll.min(desc.len().saturating_sub(1));
                desc.iter()
                    .skip(start)
                    .map(|l| (l.clone(), false))
                    .collect()
            }
            Section::Asks => {
                let sel = d.ask;
                let first = asks.iter().position(|(i, _)| *i == sel).unwrap_or(0);
                let start = first.saturating_sub(h.saturating_sub(1));
                asks.iter()
                    .skip(start)
                    .map(|(i, l)| (l.clone(), d.focus == Section::Asks && *i == sel))
                    .collect()
            }
            _ => {
                if notes.is_empty() {
                    vec![("(no notes; c writes a comment)".to_string(), false)]
                } else {
                    let sel = d.note.unwrap_or(d.detail.notes.len() - 1);
                    let start = match d.note {
                        // Follow the newest: show the end.
                        None => notes.len().saturating_sub(h),
                        Some(_) => {
                            let first = notes.iter().position(|(i, _)| *i == sel).unwrap_or(0);
                            let last = notes.iter().rposition(|(i, _)| *i == sel).unwrap_or(0);
                            last.saturating_sub(h.saturating_sub(1)).min(first)
                        }
                    };
                    notes
                        .iter()
                        .skip(start)
                        .map(|(i, l)| (l.clone(), d.focus == Section::Notes && *i == sel))
                        .collect()
                }
            }
        };
        for (l, hl) in rows.into_iter().take(h) {
            if y >= section_end {
                break;
            }
            let st = if hl {
                style::selected()
            } else {
                Style::default()
            };
            draw::put(buf, x + 2, y, &l, w - 3, st);
            y += 1;
        }
        y = section_end;
    }
    draw::hline(buf, x, bottom - 1, w, "└", "┘", "┴", &[], None);
}

pub(crate) const HINTS: &str =
    "e desc  t title  m status  p prio  l labels  d deps  c comment  ? more";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_edits() {
        let cur = vec!["core".to_string(), "m1".to_string()];
        assert_eq!(parse_set_edit("+x -m1", &cur).unwrap(), vec!["+x", "-m1"]);
        assert_eq!(
            parse_set_edit("core, m2", &cur).unwrap(),
            vec!["-m1", "+m2"]
        );
        assert_eq!(parse_set_edit("", &cur).unwrap(), vec!["-core", "-m1"]);
        assert!(parse_set_edit("+x y", &cur).is_err());
    }

    #[test]
    fn rows_are_split() {
        assert_eq!(split_rows(8, &[4, 4]), vec![4, 4]);
        assert_eq!(split_rows(10, &[4, 4]), vec![4, 6]);
        assert_eq!(split_rows(6, &[10, 2]), vec![4, 2]);
        assert_eq!(split_rows(6, &[10, 10]), vec![3, 3]);
    }
}
