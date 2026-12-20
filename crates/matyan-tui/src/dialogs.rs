//! Boxes in the middle of the screen: menus, prompts, forms, confirmations, the answer box, the
//! sync result, help. `Esc` closes them without writing anything (ui.md section 2).

use matyan_core::query::Category;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::Style;
use serde_json::Value;

use crate::app::{App, EditPurpose, Nav, ScreenKind};
use crate::backend::{NewTicket, TicketUpdate, UiBackend, UiError};
use crate::draw::{self, style};
use crate::input::{LineInput, TextArea};
use crate::keys::{self, ch};
use crate::model::{AskInfo, KnownProject, SyncReport, SyncStatus};
use crate::text;

#[derive(Debug)]
pub(crate) enum Overlay {
    Help,
    /// The move menu: choose a status (ui.md section 4).
    Move {
        ticket: String,
        cursor: usize,
        /// The status when the menu opened.
        seen: String,
    },
    /// `p` was pressed; waiting for `0`–`4`.
    Priority {
        ticket: String,
    },
    Prompt(Prompt),
    TextBox(TextBox),
    Confirm(Confirm),
    Answer(AnswerBox),
    Form(NewForm),
    Save(Save),
    Bulk(Bulk),
    Sync(SyncBox),
    Message(Message),
    Projects {
        list: Vec<KnownProject>,
        cursor: usize,
    },
    CycleDeps(CycleDeps),
}

impl Overlay {
    pub fn name(&self) -> &'static str {
        match self {
            Overlay::Help => "help",
            Overlay::Move { .. } => "move",
            Overlay::Priority { .. } => "priority",
            Overlay::Prompt(_) => "prompt",
            Overlay::TextBox(_) => "text",
            Overlay::Confirm(_) => "confirm",
            Overlay::Answer(_) => "answer",
            Overlay::Form(_) => "new",
            Overlay::Save(_) => "save",
            Overlay::Bulk(_) => "bulk",
            Overlay::Sync(_) => "sync",
            Overlay::Message(_) => "message",
            Overlay::Projects { .. } => "projects",
            Overlay::CycleDeps(_) => "cycle",
        }
    }
}

#[derive(Debug)]
pub(crate) struct Prompt {
    pub title: String,
    pub label: String,
    pub input: LineInput,
    pub purpose: PromptPurpose,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PromptPurpose {
    Filter,
    /// A field of a ticket, with the value the human saw when the prompt opened.
    Field {
        ticket: String,
        field: String,
        seen: Value,
    },
    /// A set of a ticket, with the elements the prompt showed: a list that replaces the set is
    /// compared with those, so an element someone else added meanwhile is not removed (ui.md
    /// section 5, editing rules).
    Labels(String, Vec<String>),
    Deps(String, Vec<String>),
    Links(String, Vec<String>),
    /// `e` on a field conflict.
    ConflictValue {
        conflict: String,
    },
    /// `e` on a delete or create conflict: `<name> = <value>`.
    ConflictSet {
        conflict: String,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct TextBox {
    pub title: String,
    pub area: TextArea,
    pub purpose: TextPurpose,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TextPurpose {
    Comment(String),
    /// `R` in the inbox: the reason, written with the move to `default_status`.
    Return(String),
    /// `0` in the answer box.
    OwnAnswer(AskInfo),
}

#[derive(Debug)]
pub(crate) struct Confirm {
    pub lines: Vec<String>,
    pub action: ConfirmAction,
}

#[derive(Debug)]
pub(crate) enum ConfirmAction {
    Delete(String),
    Takeover(String),
    /// Write anyway, after a field changed while the human was editing it.
    Write(Box<TicketUpdate>),
    /// Discard staged conflict choices, then go.
    Discard(Nav),
    /// Discard staged conflict choices, then switch to the project of this manifest.
    Switch(String),
}

#[derive(Debug)]
pub(crate) struct AnswerBox {
    pub ask: AskInfo,
    /// `1`..=n for an option, `0` for the human's own answer.
    pub cursor: usize,
}

/// The new-ticket form (`n`).
#[derive(Debug, Clone)]
pub(crate) struct NewForm {
    pub title: LineInput,
    pub ticket_type: LineInput,
    pub priority: Option<u8>,
    pub labels: LineInput,
    pub status: String,
    pub description: Option<String>,
    pub focus: usize,
}

impl NewForm {
    pub fn new(status: String) -> Self {
        NewForm {
            title: LineInput::default(),
            ticket_type: LineInput::default(),
            priority: None,
            labels: LineInput::default(),
            status,
            description: None,
            focus: 0,
        }
    }
}

/// The save confirmation of the conflict review (ui.md section 6.4).
#[derive(Debug)]
pub(crate) struct Save {
    pub ticket: String,
    pub lines: Vec<String>,
    pub update: TicketUpdate,
}

/// The confirmation of `M`, `O` or `T` in the inbox (ui.md section 6.5).
#[derive(Debug)]
pub(crate) struct Bulk {
    pub lines: Vec<String>,
    pub updates: Vec<TicketUpdate>,
}

#[derive(Debug)]
pub(crate) struct SyncBox {
    pub result: Result<SyncReport, UiError>,
    pub opened_ms: u64,
    /// Close by itself after 5 seconds: nothing new to review.
    pub auto_close: bool,
}

#[derive(Debug)]
pub(crate) struct Message {
    pub title: String,
    pub lines: Vec<String>,
}

#[derive(Debug)]
pub(crate) struct CycleDeps {
    /// `(ticket, dep)` edges of the loop.
    pub edges: Vec<(String, String)>,
    pub cursor: usize,
}

const FORM_FIELDS: usize = 5;

impl<B: UiBackend> App<B> {
    pub(crate) fn overlay_key(&mut self, k: &KeyEvent) {
        let Some(ov) = self.overlay.take() else {
            return;
        };
        let esc = k.code == KeyCode::Esc;
        let back = match ov {
            Overlay::Help | Overlay::Message(_) => None,
            Overlay::Move {
                ticket,
                mut cursor,
                seen,
            } => {
                let n = self.snap.settings.statuses.len();
                if esc {
                    None
                } else if keys::up(k) {
                    cursor = cursor.saturating_sub(1);
                    Some(Overlay::Move {
                        ticket,
                        cursor,
                        seen,
                    })
                } else if keys::down(k) {
                    cursor = (cursor + 1).min(n.saturating_sub(1));
                    Some(Overlay::Move {
                        ticket,
                        cursor,
                        seen,
                    })
                } else if k.code == KeyCode::Enter {
                    if let Some(s) = self.snap.settings.statuses.get(cursor) {
                        let name = s.name.clone();
                        if name == seen {
                            self.say(format!("{ticket} is already {name}"));
                        } else {
                            self.set_status(&ticket, &name, &seen);
                        }
                    }
                    None
                } else {
                    Some(Overlay::Move {
                        ticket,
                        cursor,
                        seen,
                    })
                }
            }
            Overlay::Priority { ticket } => {
                match keys::digit(k) {
                    Some(p) if p <= 4 => {
                        let mut u = TicketUpdate::new(ticket);
                        u.priority = Some(p);
                        self.write_update(u);
                    }
                    Some(_) => self.say("a priority is 0 (most urgent) to 4"),
                    None => {}
                }
                None
            }
            Overlay::Prompt(mut p) => {
                if esc {
                    None
                } else if k.code == KeyCode::Enter {
                    self.prompt_done(p);
                    None
                } else {
                    p.input.key(k);
                    Some(Overlay::Prompt(p))
                }
            }
            Overlay::TextBox(mut t) => {
                if esc {
                    None
                } else if keys::ctrl(k, 's') {
                    // The box stays open while it writes: if the write fails, the text is
                    // still there to try again (behind the lock box, if that is the error).
                    self.overlay = Some(Overlay::TextBox(t.clone()));
                    if self.text_done(t) && matches!(self.overlay, Some(Overlay::TextBox(_))) {
                        self.overlay = None;
                    }
                    None
                } else if keys::ctrl(k, 'e') {
                    self.open_editor(t.area.text(), "md", EditPurpose::TextBox);
                    Some(Overlay::TextBox(t))
                } else {
                    t.area.key(k);
                    Some(Overlay::TextBox(t))
                }
            }
            Overlay::Confirm(c) => {
                if matches!(ch(k), Some('y') | Some('Y')) {
                    self.confirmed(c.action);
                }
                None
            }
            Overlay::Answer(mut a) => self.answer_key(k, &mut a).then_some(Overlay::Answer(a)),
            Overlay::Form(mut f) => self.form_key(k, &mut f).then_some(Overlay::Form(f)),
            Overlay::Save(s) => {
                if k.code == KeyCode::Enter {
                    self.save_review(s);
                    None
                } else if esc {
                    None
                } else {
                    Some(Overlay::Save(s))
                }
            }
            Overlay::Bulk(b) => {
                if k.code == KeyCode::Enter {
                    self.write_bulk(b.updates);
                    None
                } else if esc {
                    None
                } else {
                    Some(Overlay::Bulk(b))
                }
            }
            Overlay::Sync(b) => {
                match ch(k) {
                    Some('i') => {
                        if let Ok(r) = &b.result
                            && let Some(cf) = r.new_conflicts.first()
                        {
                            let ticket = self
                                .snap
                                .inbox
                                .conflicts
                                .iter()
                                .find(|c| &c.id == cf)
                                .map(|c| c.ticket.clone());
                            match ticket {
                                // Opening it would replace the review showing: with staged
                                // choices, go by the inbox, which asks first.
                                Some(t) if self.staged_choices() == 0 => {
                                    self.open_review(&t, Some(cf))
                                }
                                _ => self.navigate(Nav::Inbox),
                            }
                        } else {
                            self.navigate(Nav::Inbox);
                        }
                    }
                    Some('s') if b.result.as_ref().map_or(true, |r| r.status.is_failure()) => {
                        self.start_sync()
                    }
                    _ => {}
                }
                None
            }
            Overlay::Projects { list, mut cursor } => {
                if esc {
                    None
                } else if keys::up(k) {
                    cursor = cursor.saturating_sub(1);
                    Some(Overlay::Projects { list, cursor })
                } else if keys::down(k) {
                    cursor = (cursor + 1).min(list.len().saturating_sub(1));
                    Some(Overlay::Projects { list, cursor })
                } else if k.code == KeyCode::Enter {
                    if let Some(p) = list.get(cursor) {
                        if p.current {
                            self.say("this project is open");
                        } else {
                            let m = p.manifest.clone();
                            if !self.ask_discard(ConfirmAction::Switch(m.clone())) {
                                self.switch_project(&m);
                            }
                        }
                    }
                    None
                } else {
                    Some(Overlay::Projects { list, cursor })
                }
            }
            Overlay::CycleDeps(mut c) => {
                if esc {
                    None
                } else if keys::up(k) {
                    c.cursor = c.cursor.saturating_sub(1);
                    Some(Overlay::CycleDeps(c))
                } else if keys::down(k) {
                    c.cursor = (c.cursor + 1).min(c.edges.len().saturating_sub(1));
                    Some(Overlay::CycleDeps(c))
                } else if k.code == KeyCode::Enter {
                    if let Some((t, dep)) = c.edges.get(c.cursor).cloned() {
                        let mut u = TicketUpdate::new(t);
                        u.deps = vec![format!("-{dep}")];
                        self.write_update(u);
                    }
                    None
                } else {
                    Some(Overlay::CycleDeps(c))
                }
            }
        };
        if self.overlay.is_none() {
            self.overlay = back;
        }
    }

    fn prompt_done(&mut self, p: Prompt) {
        let input = p.input.text();
        let kind = p.purpose_kind();
        match p.purpose {
            PromptPurpose::Filter => self.set_filter(&input),
            PromptPurpose::Field {
                ticket,
                field,
                seen,
            } => {
                let mut u = TicketUpdate::new(ticket);
                let value = input.trim();
                match field.as_str() {
                    "title" => {
                        if value.is_empty() {
                            return self.say("a title can't be empty");
                        }
                        u.title = Some(value.to_string());
                    }
                    "assignee" => {
                        u.assignee = Some((!value.is_empty()).then(|| value.to_string()));
                    }
                    _ => {
                        u.fields
                            .insert(field.clone(), Value::String(value.to_string()));
                    }
                }
                let new = crate::detail::new_value_of(&u, &field).unwrap_or(Value::Null);
                if new == seen {
                    return self.say(format!("{field} unchanged"));
                }
                self.write_guarded(u, &field, &seen);
            }
            PromptPurpose::Labels(t, seen)
            | PromptPurpose::Deps(t, seen)
            | PromptPurpose::Links(t, seen) => match crate::detail::parse_set_edit(&input, &seen) {
                Ok(changes) if changes.is_empty() => self.say("nothing changed"),
                Ok(changes) => {
                    let mut u = TicketUpdate::new(t);
                    match kind {
                        0 => u.labels = changes,
                        1 => u.deps = changes,
                        _ => u.links = changes,
                    }
                    self.write_update(u);
                }
                Err(e) => self.say(e),
            },
            PromptPurpose::ConflictValue { conflict } => {
                self.review_value_entered(&conflict, &input, false)
            }
            PromptPurpose::ConflictSet { conflict } => {
                self.review_value_entered(&conflict, &input, true)
            }
        }
    }

    /// `Ctrl-S` in a multi-line box. Returns whether the box can close: false when the write
    /// failed, so that the text is not lost.
    fn text_done(&mut self, t: TextBox) -> bool {
        let body = t.area.text();
        let body = body.trim_end_matches('\n').to_string();
        if body.trim().is_empty() {
            self.say("nothing written: the text is empty");
            return true;
        }
        match t.purpose {
            TextPurpose::Comment(id) => {
                let mut u = TicketUpdate::new(id);
                u.comment = Some(body);
                self.write_update(u)
            }
            TextPurpose::Return(id) => {
                let status = self.snap.settings.default_status.clone();
                let mut u = TicketUpdate::new(id);
                u.status = Some(status);
                u.comment = Some(body);
                self.write_update(u)
            }
            TextPurpose::OwnAnswer(ask) => self.write_with(|b| b.answer(&ask.id, &body)).is_some(),
        }
    }

    fn confirmed(&mut self, action: ConfirmAction) {
        match action {
            ConfirmAction::Delete(id) => {
                let mut u = TicketUpdate::new(id);
                u.deleted = Some(true);
                self.write_update(u);
            }
            ConfirmAction::Takeover(id) => {
                self.write_with(|b| b.claim(&id, true));
            }
            ConfirmAction::Write(u) => {
                self.write_update(*u);
            }
            ConfirmAction::Discard(nav) => {
                if let Some(r) = self.review_mut() {
                    for row in &mut r.rows {
                        row.staged = None;
                    }
                }
                self.navigate_now(nav);
            }
            ConfirmAction::Switch(manifest) => self.switch_project(&manifest),
        }
    }

    /// Writes the bulk resolutions of section 6.5, one change per ticket, and reports them in
    /// one toast, followed by each write that failed and each resolution that was skipped.
    fn write_bulk(&mut self, updates: Vec<TicketUpdate>) {
        if self.refuse_read_only() {
            return;
        }
        let n = updates.len();
        let mut written = 0;
        let mut notes: Vec<String> = Vec::new();
        let mut locked: Option<UiError> = None;
        for u in updates {
            let id = u.id.clone();
            match self.backend.update(u) {
                Ok(report) => {
                    written += 1;
                    notes.extend(report.skipped);
                }
                Err(e) if e.is_locked() => {
                    locked.get_or_insert(e);
                }
                Err(e) => notes.push(format!("{id}: {e}")),
            }
        }
        self.reload(true);
        self.say(format!(
            "wrote {} of {n}",
            text::count(written, "change", "changes")
        ));
        for m in notes {
            self.say(m);
        }
        if let Some(e) = locked {
            self.show_error(e);
        }
    }

    /// Keys of the answer box. Returns whether the box stays open.
    fn answer_key(&mut self, k: &KeyEvent, a: &mut AnswerBox) -> bool {
        let n = a.ask.options.len();
        if k.code == KeyCode::Esc {
            return false;
        }
        // The order of the lines: options 1..=n, then 0.
        let order: Vec<usize> = (1..=n).chain(std::iter::once(0)).collect();
        let pos = order.iter().position(|&c| c == a.cursor).unwrap_or(0);
        if keys::up(k) {
            a.cursor = order[pos.saturating_sub(1)];
            return true;
        }
        if keys::down(k) {
            a.cursor = order[(pos + 1).min(order.len() - 1)];
            return true;
        }
        if let Some(d) = keys::digit(k) {
            let d = usize::from(d);
            if d == 0 {
                self.open_own_answer(a.ask.clone());
                return false;
            }
            if d <= n {
                a.cursor = d;
            } else {
                self.say(format!(
                    "this ask has {}",
                    text::count(n, "option", "options")
                ));
            }
            return true;
        }
        if k.code == KeyCode::Enter {
            if a.cursor == 0 {
                self.open_own_answer(a.ask.clone());
                return false;
            }
            let answer = a.ask.options[a.cursor - 1].clone();
            let id = a.ask.id.clone();
            self.write_with(|b| b.answer(&id, &answer));
            return false;
        }
        true
    }

    fn open_own_answer(&mut self, ask: AskInfo) {
        self.overlay = Some(Overlay::TextBox(TextBox {
            title: format!("Answer {}", text::short_ask(&ask.id)),
            area: TextArea::new(""),
            purpose: TextPurpose::OwnAnswer(ask),
        }));
    }

    /// Keys of the new-ticket form. Returns whether the form stays open.
    fn form_key(&mut self, k: &KeyEvent, f: &mut NewForm) -> bool {
        match k.code {
            KeyCode::Esc => return false,
            KeyCode::Tab | KeyCode::Down => {
                f.focus = (f.focus + 1) % FORM_FIELDS;
                return true;
            }
            KeyCode::BackTab | KeyCode::Up => {
                f.focus = (f.focus + FORM_FIELDS - 1) % FORM_FIELDS;
                return true;
            }
            KeyCode::Enter => {
                let title = f.title.text().trim().to_string();
                if title.is_empty() {
                    self.say("a title is required");
                    return true;
                }
                if self.refuse_human_only(&f.status.clone()) {
                    return true;
                }
                let labels = f
                    .labels
                    .text()
                    .split([',', ' '])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                let t = f.ticket_type.text().trim().to_string();
                let new = NewTicket {
                    title,
                    ticket_type: (!t.is_empty()).then_some(t),
                    priority: f.priority,
                    labels,
                    status: (f.status != self.snap.settings.default_status)
                        .then(|| f.status.clone()),
                    description: f.description.clone(),
                };
                // The form stays open while it writes: if the write fails, what was typed is
                // still there (behind the lock box, if that is the error).
                self.overlay = Some(Overlay::Form(f.clone()));
                if let Some(report) = self.write_with(|b| b.create(new)) {
                    if matches!(self.overlay, Some(Overlay::Form(_))) {
                        self.overlay = None;
                    }
                    if let Some(id) = report.ticket {
                        self.select_on_board(&id);
                    }
                }
                return false;
            }
            _ => {}
        }
        if keys::ctrl(k, 'e') {
            let text = f.description.clone().unwrap_or_default();
            self.open_editor(text, "md", EditPurpose::FormDescription);
            return true;
        }
        match f.focus {
            0 => {
                f.title.key(k);
            }
            1 => {
                f.ticket_type.key(k);
            }
            2 => match k.code {
                KeyCode::Left => f.priority = f.priority.and_then(|p| p.checked_sub(1)),
                KeyCode::Right => f.priority = Some(f.priority.map_or(0, |p| (p + 1).min(4))),
                KeyCode::Backspace => f.priority = None,
                _ => {
                    if let Some(d) = keys::digit(k).filter(|d| *d <= 4) {
                        f.priority = Some(d);
                    }
                }
            },
            3 => {
                f.labels.key(k);
            }
            _ => {
                // The project's `statuses` may be an empty list (format.md section 9).
                let names = self.status_names();
                let i = names.iter().position(|n| *n == f.status).unwrap_or(0);
                let to = match k.code {
                    KeyCode::Left => names.get(i.saturating_sub(1)),
                    KeyCode::Right => names.get((i + 1).min(names.len().saturating_sub(1))),
                    _ => None,
                };
                if let Some(s) = to {
                    f.status = s.clone();
                }
            }
        }
        true
    }

    /// Puts the board's cursor on a ticket.
    fn select_on_board(&mut self, id: &str) {
        let Some(t) = self.snap.ticket(id) else {
            return;
        };
        let cat = Category::ALL
            .iter()
            .position(|c| *c == t.category)
            .unwrap_or(0);
        if let Some(row) = crate::board::column(&self.board, &self.snap, t.category)
            .iter()
            .position(|x| x.id == id)
        {
            if cat >= 4 {
                self.board.show_closed = true;
            }
            self.board.cat = cat;
            self.board.rows[cat] = row;
            self.board.selected = Some(id.to_string());
        }
    }
}

impl Prompt {
    /// 0 labels, 1 deps, 2 links.
    fn purpose_kind(&self) -> u8 {
        match self.purpose {
            PromptPurpose::Labels(..) => 0,
            PromptPurpose::Deps(..) => 1,
            _ => 2,
        }
    }
}

// ------------------------------------------------------------------ rendering

/// The footer of the save box, placed as in ui.md section 6.4.
const SAVE_FOOTER: &str = "                  Enter save    Esc back to editing";
/// The footer of the sync box, placed as in ui.md section 8.
const SYNC_FOOTER: &str = "                              any key to close";
/// The question in the answer box wraps at this width, for a readable measure.
const ASK_MEASURE: usize = 52;

fn plain(lines: impl IntoIterator<Item = String>) -> Vec<(String, Style)> {
    lines.into_iter().map(|l| (l, Style::default())).collect()
}

pub(crate) fn render<B: UiBackend>(app: &App<B>, buf: &mut Buffer, area: Rect) {
    let Some(ov) = &app.overlay else { return };
    match ov {
        Overlay::Help => render_help(app, buf, area),
        Overlay::Move { ticket, cursor, .. } => {
            let s = &app.snap.settings;
            let names: Vec<String> = s
                .statuses
                .iter()
                .map(|x| {
                    if s.is_human_only(&x.name) {
                        format!("{} *", x.name)
                    } else {
                        x.name.clone()
                    }
                })
                .collect();
            // Room for ` *` on every name, then three spaces before the category.
            let nw = s
                .statuses
                .iter()
                .map(|x| text::width(&x.name))
                .max()
                .unwrap_or(4)
                + 5;
            let agent = app.snap.status.agent_mode;
            let mut lines: Vec<(String, Style)> = s
                .statuses
                .iter()
                .zip(&names)
                .enumerate()
                .map(|(i, (x, n))| {
                    let m = if i == *cursor { '>' } else { ' ' };
                    let mut st = if i == *cursor {
                        style::bold()
                    } else {
                        Style::default()
                    };
                    if agent && s.is_human_only(&x.name) {
                        st = st.patch(style::dim());
                    }
                    (format!("{m} {}{}", text::pad(n, nw), x.category), st)
                })
                .collect();
            if s.statuses.iter().any(|x| s.is_human_only(&x.name)) {
                let note = if agent {
                    "* only a human may set it (refused here)"
                } else {
                    "* only a human may set it"
                };
                lines.push((note.into(), Style::default()));
            }
            draw::text_box(buf, area, &format!("Move {ticket} to"), &lines, None);
        }
        Overlay::Priority { ticket } => {
            draw::text_box(
                buf,
                area,
                &format!("Priority of {ticket}"),
                &plain(["0 1 2 3 4  (0 is the most urgent)   Esc cancel".to_string()]),
                None,
            );
        }
        Overlay::Prompt(p) => {
            let w = (text::width(&p.label) + 4)
                .max(60)
                .min(usize::from(area.width)) as u16;
            let r = draw::text_box(
                buf,
                area,
                &p.title,
                &[
                    (p.label.clone(), style::dim()),
                    (String::new(), Style::default()),
                    (String::new(), Style::default()),
                    ("Enter save   Esc cancel".into(), style::dim()),
                ],
                Some(w),
            );
            draw_input(buf, r.x + 2, r.y + 3, r.width.saturating_sub(4), &p.input);
        }
        Overlay::TextBox(t) => render_text_box(buf, area, t),
        Overlay::Confirm(c) => {
            draw::text_box(buf, area, "Confirm", &plain(c.lines.clone()), None);
        }
        Overlay::Answer(a) => render_answer(app, buf, area, a),
        Overlay::Form(f) => render_form(app, buf, area, f),
        Overlay::Save(s) => {
            let mut lines = vec!["One change will be written:".to_string()];
            lines.extend(s.lines.iter().map(|l| format!("  {l}")));
            lines.push("It is current here at once, and on other machines after sync.".into());
            lines.push(String::new());
            lines.push(SAVE_FOOTER.into());
            draw::text_box(
                buf,
                area,
                &format!("Save the resolution of {}", s.ticket),
                &plain(lines),
                Some(70),
            );
        }
        Overlay::Bulk(b) => {
            let mut lines = b.lines.clone();
            lines.push(String::new());
            lines.push("Enter save   Esc cancel".into());
            draw::text_box(
                buf,
                area,
                "Resolve every listed conflict",
                &plain(lines),
                None,
            );
        }
        Overlay::Sync(b) => render_sync(buf, area, b),
        Overlay::Message(m) => {
            let mut lines = m.lines.clone();
            lines.push(String::new());
            lines.push("any key to close".into());
            draw::text_box(buf, area, &m.title, &plain(lines), None);
        }
        Overlay::Projects { list, cursor } => {
            let mut lines: Vec<(String, Style)> = list
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let m = if i == *cursor { '>' } else { ' ' };
                    let cur = if p.current { "  (open)" } else { "" };
                    (
                        format!("{m} {} ({})  {}{cur}", p.project, p.prefix, p.manifest),
                        Style::default(),
                    )
                })
                .collect();
            lines.push((String::new(), Style::default()));
            lines.push(("Enter open   Esc cancel".into(), style::dim()));
            draw::text_box(buf, area, "Projects on this machine", &lines, None);
        }
        Overlay::CycleDeps(c) => {
            let mut lines: Vec<(String, Style)> = c
                .edges
                .iter()
                .enumerate()
                .map(|(i, (t, d))| {
                    let m = if i == c.cursor { '>' } else { ' ' };
                    (
                        format!("{m} {t} -> {d}   (remove {d} from the deps of {t})"),
                        Style::default(),
                    )
                })
                .collect();
            lines.push((String::new(), Style::default()));
            lines.push(("Enter remove   Esc cancel".into(), style::dim()));
            draw::text_box(
                buf,
                area,
                "Remove a dependency to break the loop",
                &lines,
                None,
            );
        }
    }
}

/// The part of a line of input that fits in `w` cells with the cursor (before `chars[cursor]`)
/// visible: the text shown, and the cursor's offset in cells from its start. Widths are
/// counted in cells, not characters, so wide characters (CJK, emoji) scroll right too.
fn input_window(chars: &[char], cursor: usize, w: usize) -> (String, usize) {
    let cells = |c: char| text::width(&text::clean(c.encode_utf8(&mut [0u8; 4])));
    let cursor = cursor.min(chars.len());
    // Leave a cell for the cursor itself.
    let room = w.saturating_sub(1);
    let (mut start, mut before) = (cursor, 0);
    while start > 0 && before + cells(chars[start - 1]) <= room {
        start -= 1;
        before += cells(chars[start]);
    }
    let mut shown = String::new();
    let mut used = 0;
    for &c in &chars[start..] {
        if used + cells(c) > w {
            break;
        }
        shown.push(c);
        used += cells(c);
    }
    (shown, before)
}

fn draw_input(buf: &mut Buffer, x: u16, y: u16, w: u16, input: &LineInput) {
    let chars: Vec<char> = input.text().chars().collect();
    // Scroll so the cursor is visible.
    let wv = w.saturating_sub(3);
    let (shown, at) = input_window(&chars, input.cursor(), usize::from(wv));
    draw::put(buf, x, y, "> ", 2, style::bold());
    draw::put(buf, x + 2, y, &shown, wv, Style::default());
    let cx = x + 2 + at as u16;
    if cx < x + w {
        draw::restyle(buf, cx, y, 1, style::selected());
    }
}

fn render_text_box(buf: &mut Buffer, area: Rect, t: &TextBox) {
    let w = 72u16.min(area.width);
    let lines = t.area.lines();
    let body_h = (lines.len() + 1).clamp(4, usize::from(area.height.saturating_sub(6)).max(4));
    let h = (body_h + 4) as u16;
    let r = draw::centered(area, w, h);
    draw::boxed(buf, r, Some(&t.title));
    let (row, col) = t.area.cursor();
    let start = row.saturating_sub(body_h - 1);
    let tw = r.width.saturating_sub(4);
    for (k, l) in lines.iter().enumerate().skip(start).take(body_h) {
        let y = r.y + 1 + (k - start) as u16;
        if k == row {
            // The cursor's line scrolls sideways so the cursor stays in the box.
            let chars: Vec<char> = l.chars().collect();
            let (shown, at) = input_window(&chars, col, usize::from(tw));
            draw::put(buf, r.x + 2, y, &shown, tw, Style::default());
            let cx = r.x + 2 + at as u16;
            if cx < r.right() - 1 {
                draw::restyle(buf, cx, y, 1, style::selected());
            }
        } else {
            draw::put(buf, r.x + 2, y, l, tw, Style::default());
        }
    }
    draw::put(
        buf,
        r.x + 2,
        r.bottom() - 2,
        "Ctrl-S save   Ctrl-E editor   Enter new line   Esc cancel",
        r.width.saturating_sub(4),
        style::dim(),
    );
}

fn render_answer<B: UiBackend>(app: &App<B>, buf: &mut Buffer, area: Rect, a: &AnswerBox) {
    let ask = &a.ask;
    let on = ask
        .ticket
        .as_deref()
        .map(|t| format!(" on {t}"))
        .unwrap_or_default();
    let mut lines: Vec<(String, Style)> = vec![(
        format!(
            "Asked by {}{on}, {}",
            ask.actor,
            text::month_day_time(ask.hlc.wall_ms, app.tz)
        ),
        Style::default(),
    )];
    for l in text::wrap(&ask.question, ASK_MEASURE) {
        lines.push((l, style::bold()));
    }
    if let Some(ans) = &ask.answer {
        lines.push((
            format!(
                "Answered by {}: \"{}\"; the last answer wins.",
                ans.actor,
                text::clean(&ans.text)
            ),
            style::yellow(),
        ));
    }
    lines.push((String::new(), Style::default()));
    for (i, o) in ask.options.iter().enumerate() {
        let m = if a.cursor == i + 1 { '>' } else { ' ' };
        let st = if a.cursor == i + 1 {
            style::bold()
        } else {
            Style::default()
        };
        lines.push((format!("{m} {}) {}", i + 1, text::clean(o)), st));
    }
    let m = if a.cursor == 0 { '>' } else { ' ' };
    lines.push((format!("{m} 0) write my own answer"), Style::default()));
    lines.push((String::new(), Style::default()));
    lines.push((
        "Enter save   1-9 pick   0 own answer   Esc cancel".into(),
        style::dim(),
    ));
    draw::text_box(
        buf,
        area,
        &format!("Answer {}", text::short_ask(&ask.id)),
        &lines,
        Some(68),
    );
}

fn render_form<B: UiBackend>(app: &App<B>, buf: &mut Buffer, area: Rect, f: &NewForm) {
    let w = 64u16.min(area.width);
    let r = draw::centered(area, w, 12);
    draw::boxed(buf, r, Some("New ticket"));
    let fw = r.width.saturating_sub(14);
    let rows: [(&str, String); FORM_FIELDS] = [
        ("title", f.title.text()),
        ("type", f.ticket_type.text()),
        (
            "priority",
            f.priority
                .map_or("< none >".into(), |p| format!("< p{p} >")),
        ),
        ("labels", f.labels.text()),
        ("status", format!("< {} >", f.status)),
    ];
    for (i, (name, value)) in rows.iter().enumerate() {
        let y = r.y + 1 + i as u16;
        let st = if f.focus == i {
            style::bold()
        } else {
            Style::default()
        };
        let m = if f.focus == i { ">" } else { " " };
        draw::put(buf, r.x + 2, y, &format!("{m} {name}"), 11, st);
        match i {
            0 => draw_field(buf, r.x + 13, y, fw, &f.title, f.focus == i),
            1 => draw_field(buf, r.x + 13, y, fw, &f.ticket_type, f.focus == i),
            3 => draw_field(buf, r.x + 13, y, fw, &f.labels, f.focus == i),
            _ => {
                draw::put(buf, r.x + 13, y, value, fw, st);
            }
        }
    }
    let desc = match &f.description {
        Some(d) => format!(
            "description: {} (Ctrl-E edits it)",
            text::count(d.lines().count(), "line", "lines")
        ),
        None => "description: none (Ctrl-E writes it in the editor)".into(),
    };
    draw::put(
        buf,
        r.x + 2,
        r.y + 7,
        &desc,
        r.width.saturating_sub(4),
        style::dim(),
    );
    let human = app.snap.settings.is_human_only(&f.status);
    if human {
        draw::put(
            buf,
            r.x + 2,
            r.y + 8,
            "* only a human may set this status",
            r.width.saturating_sub(4),
            style::dim(),
        );
    }
    draw::put(
        buf,
        r.x + 2,
        r.bottom() - 2,
        "Enter create   Tab next   <- -> change   Esc cancel",
        r.width.saturating_sub(4),
        style::dim(),
    );
}

fn draw_field(buf: &mut Buffer, x: u16, y: u16, w: u16, input: &LineInput, focused: bool) {
    if focused {
        // Scroll so the cursor is visible.
        let chars: Vec<char> = input.text().chars().collect();
        let (shown, at) = input_window(&chars, input.cursor(), usize::from(w));
        draw::put(buf, x, y, &shown, w, style::bold());
        let cx = x + at as u16;
        if cx < x + w {
            draw::restyle(buf, cx, y, 1, style::selected());
        }
    } else {
        draw::put(buf, x, y, &input.text(), w, Style::default());
    }
}

/// The lines of the sync result box (ui.md section 8).
pub(crate) fn sync_lines(r: &SyncReport) -> (String, Vec<(String, Style)>) {
    let mut out: Vec<(String, Style)> = Vec::new();
    let mut push = |s: String| out.push((s, Style::default()));
    match r.status {
        SyncStatus::NotAvailable => {
            push(
                r.message
                    .clone()
                    .unwrap_or_else(|| "sync: not available for dir: data".into()),
            );
            push(SYNC_FOOTER.into());
            return ("Sync".into(), out);
        }
        SyncStatus::Rejected => {
            push(format!(
                "The remote has {}; nothing was merged and local data is safe. Run matyan doctor.",
                text::count(
                    r.rejected.len(),
                    "invalid change file",
                    "invalid change files"
                )
            ));
            for f in &r.rejected {
                push(f.path.clone());
                push(format!("  {}", f.reason));
            }
            return ("Sync refused the remote data".into(), wrap_lines(out, 60));
        }
        s if s.is_failure() => {
            let what = match s {
                SyncStatus::Offline => "offline: the remote could not be reached",
                SyncStatus::Auth => "authentication failed",
                SyncStatus::PushFailed => "the push was still rejected after the retries",
                SyncStatus::PushRefused => "the remote refused the push",
                _ => "the sync failed",
            };
            push(what.into());
            if let Some(m) = &r.message {
                push(m.clone());
            }
            for l in r.git_stderr.iter().rev().take(5).rev() {
                push(format!("  {l}"));
            }
            push("Local changes are safe and stay pending.".into());
            push(String::new());
            push("s retry   any key to close".into());
            return ("Sync failed".into(), wrap_lines(out, 70));
        }
        _ => {}
    }
    let first = match (r.committed, r.pushed, r.status) {
        (c, _, SyncStatus::CommittedOnly) => format!(
            "committed {}; no remote configured",
            text::count(c as usize, "change", "changes")
        ),
        (0, 0, _) => "nothing to commit or push".into(),
        (0, p, _) => format!("pushed {}", text::count(p as usize, "change", "changes")),
        (c, 0, _) => format!(
            "committed {}; nothing to push",
            text::count(c as usize, "change", "changes")
        ),
        (c, _, _) => format!(
            "committed {}; pushed",
            text::count(c as usize, "change", "changes")
        ),
    };
    push(first);
    if r.received > 0 {
        push(format!(
            "received {} on {}",
            text::count(r.received as usize, "change", "changes"),
            text::count(r.received_tickets.len(), "ticket", "tickets")
        ));
    } else if r.status != SyncStatus::CommittedOnly {
        push("nothing received".into());
    }
    match r.new_conflicts.len() {
        0 => {}
        1 => push("1 new conflict: press i to review it".into()),
        n => push(format!("{n} new conflicts: press i to review them")),
    }
    for c in &r.claims_lost {
        push(format!("claim lost: {c}"));
    }
    for w in &r.warnings {
        push(format!("warning: {w}"));
    }
    push(SYNC_FOOTER.into());
    ("Sync".into(), out)
}

fn wrap_lines(lines: Vec<(String, Style)>, w: usize) -> Vec<(String, Style)> {
    lines
        .into_iter()
        .flat_map(|(l, st)| text::wrap(&l, w).into_iter().map(move |x| (x, st)))
        .collect()
}

fn render_sync(buf: &mut Buffer, area: Rect, b: &SyncBox) {
    match &b.result {
        Ok(r) => {
            let (title, lines) = sync_lines(r);
            let width = if r.status.is_failure() || r.status == SyncStatus::Rejected {
                None
            } else {
                Some(52)
            };
            draw::text_box(buf, area, &title, &lines, width);
        }
        Err(e) => {
            let mut lines = wrap_lines(plain([e.to_string()]), 70);
            lines.push((
                "Local changes are safe and stay pending.".into(),
                Style::default(),
            ));
            lines.push((String::new(), Style::default()));
            lines.push(("s retry   any key to close".into(), style::dim()));
            draw::text_box(buf, area, "Sync failed", &lines, None);
        }
    }
}

fn render_help<B: UiBackend>(app: &App<B>, buf: &mut Buffer, area: Rect) {
    let (name, screen) = match app.screen() {
        ScreenKind::Detail => ("ticket", crate::keys::DETAIL),
        ScreenKind::Inbox => ("inbox", crate::keys::INBOX),
        ScreenKind::Review => ("conflict review", crate::keys::REVIEW),
        _ => ("board", crate::keys::BOARD),
    };
    let mut lines: Vec<(String, Style)> = Vec::new();
    for (k, v) in screen {
        lines.push((format!("{}{v}", text::pad_min(k, 17)), Style::default()));
    }
    lines.push((String::new(), Style::default()));
    lines.push(("Everywhere".into(), style::bold()));
    for (k, v) in crate::keys::GLOBAL {
        lines.push((format!("{}{v}", text::pad_min(k, 17)), Style::default()));
    }
    let max_lines = usize::from(area.height.saturating_sub(2));
    lines.truncate(max_lines);
    draw::text_box(buf, area, &format!("Keys: {name}"), &lines, None);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(s: &str, cursor: usize, w: usize) -> (String, usize) {
        input_window(&s.chars().collect::<Vec<_>>(), cursor, w)
    }

    #[test]
    fn an_input_scrolls_by_cells() {
        // Short text: all of it, the cursor after it.
        assert_eq!(window("abc", 3, 10), ("abc".into(), 3));
        // The cursor at the end of a long line: the end shows, with a cell for the cursor.
        assert_eq!(window("abcdefghij", 10, 5), ("ghij".into(), 4));
        // At the start: the start shows.
        assert_eq!(window("abcdefghij", 0, 5), ("abcde".into(), 0));
        // Wide characters take two cells each.
        assert_eq!(window("漢字漢字漢字", 6, 7), ("字漢字".into(), 6));
        assert_eq!(window("漢字漢字漢字", 0, 5), ("漢字".into(), 0));
        // Combining marks take none.
        assert_eq!(
            window("e\u{301}e\u{301}", 4, 3),
            ("e\u{301}e\u{301}".into(), 2)
        );
        // No room at all.
        assert_eq!(window("abc", 3, 0), (String::new(), 0));
    }
}
