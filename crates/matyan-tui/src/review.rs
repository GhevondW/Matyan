//! The conflict review (ui.md section 6, requirement R1): one ticket at a time, every
//! unresolved conflict a row, choices staged and then saved as one change.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::Style;
use serde_json::Value;

use crate::app::{App, EditPurpose, Nav, Screen};
use crate::backend::{DescriptionEdit, Resolution, ResolveChoice, TicketUpdate, UiBackend};
use crate::dialogs::{CycleDeps, Overlay, Prompt, PromptPurpose, Save};
use crate::diff3::{self, Chunk, DiffLine, MarkerLabels};
use crate::draw::{self, style};
use crate::input::LineInput;
use crate::keys::{self, ch};
use crate::model::{ConflictInfo, ConflictKind, TicketDetail};
use crate::text;

/// The label of candidate `i`: `a`, `b`, ... `z`. Only the first [`PICKABLE`] candidates
/// have a one-letter label, which is what a pick carries ([`ResolveChoice::Pick`]).
pub fn label(i: usize) -> char {
    (b'a' + (i.min(25) as u8)) as char
}

/// How many candidates a pick can name: `a` to `z`.
pub const PICKABLE: usize = 26;

/// The label of candidate `i` as the engine writes it (`a` ... `z`, `aa`, `ab`, ...), for the
/// screens.
pub fn label_text(i: usize) -> String {
    let mut n = i;
    let mut s = Vec::new();
    loop {
        s.push((b'a' + (n % 26) as u8) as char);
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    s.iter().rev().collect()
}

/// The index of a candidate label.
fn index_of(label: char) -> usize {
    (label as u8).saturating_sub(b'a') as usize
}

/// The row's name: the field, or `description`, `deleted`, `claim`, `created`, `cycle`.
pub fn row_name(c: &ConflictInfo) -> String {
    match c.kind {
        ConflictKind::Field => c.field.clone().unwrap_or_else(|| "field".into()),
        ConflictKind::Desc => "description".into(),
        ConflictKind::Delete => "deleted".into(),
        ConflictKind::Claim => "claim".into(),
        ConflictKind::Create => "created".into(),
        ConflictKind::Cycle => "cycle".into(),
    }
}

/// Whether some candidate was written on this machine. If none was, `o` and `t` are replaced
/// by `1` and `2` and the columns are labelled with the machines (ui.md section 6.2).
fn has_local(c: &ConflictInfo) -> bool {
    c.candidates.iter().any(|x| x.ours)
}

/// `ours` or `theirs` for a candidate, or its machine when no candidate is local.
pub fn side_word(c: &ConflictInfo, i: usize) -> String {
    let Some(x) = c.candidates.get(i) else {
        return "?".into();
    };
    if !has_local(c) {
        x.machine.clone()
    } else if x.ours {
        "ours".into()
    } else {
        "theirs".into()
    }
}

/// `ours` or `theirs` as the `resolve` op records it (mcp.md section 3.7).
fn resolve_word(c: &ConflictInfo, i: usize) -> &'static str {
    if c.candidates.get(i).is_some_and(|x| x.ours) {
        "ours"
    } else {
        "theirs"
    }
}

/// The single candidate on one side, if there is exactly one.
fn single(c: &ConflictInfo, ours: bool) -> Result<usize, String> {
    let found: Vec<usize> = c
        .candidates
        .iter()
        .enumerate()
        .filter(|(_, x)| x.ours == ours)
        .map(|(i, _)| i)
        .collect();
    match found.as_slice() {
        [i] => Ok(*i),
        [] if !has_local(c) => Err("neither candidate is from this machine: use 1 or 2".into()),
        [] => Err(format!(
            "no candidate is {}: use 1-9",
            if ours { "ours" } else { "theirs" }
        )),
        _ => Err(format!(
            "more than one candidate is {}: use 1-9",
            if ours { "ours" } else { "theirs" }
        )),
    }
}

/// A staged choice (ui.md section 6.3).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Staged {
    /// `m`: keep the state as it is now.
    Keep,
    /// `m` on a claim: dismiss it.
    Dismiss,
    /// `o`, `t`, `1`–`9`: take a candidate.
    Pick(usize),
    /// `e` on a field: a new value.
    Value(Value),
    /// `e` on a description: the edited text.
    Text(String),
    /// `e` on a delete or create conflict: set one field.
    Set(String, Value),
    /// `D`: delete the ticket.
    Delete,
    /// `f` on a claim: force-release the holder's claim.
    Release,
}

/// One row of the upper pane.
#[derive(Debug, Clone)]
pub(crate) struct Row {
    pub c: ConflictInfo,
    pub staged: Option<Staged>,
    /// A refresh changed this conflict under a staged choice, which was cleared.
    pub changed: bool,
    /// Edited description text kept between editor runs (markers may remain).
    pub draft: Option<String>,
}

/// The description views (`v`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum DescView {
    #[default]
    SideBySide,
    Markers,
    Diff,
}

#[derive(Debug, Clone)]
pub(crate) struct ReviewState {
    pub ticket: String,
    pub detail: TicketDetail,
    pub rows: Vec<Row>,
    pub cursor: usize,
    pub view: DescView,
    pub scroll: usize,
}

impl ReviewState {
    pub fn new(detail: TicketDetail, select: Option<&str>) -> Self {
        let rows: Vec<Row> = detail
            .conflicts
            .iter()
            .map(|c| Row {
                c: c.clone(),
                staged: None,
                changed: false,
                draft: None,
            })
            .collect();
        let cursor = select
            .and_then(|id| rows.iter().position(|r| r.c.id == id))
            .unwrap_or(0);
        ReviewState {
            ticket: detail.summary.id.clone(),
            detail,
            rows,
            cursor,
            view: DescView::default(),
            scroll: 0,
        }
    }

    pub fn staged_count(&self) -> usize {
        self.rows.iter().filter(|r| r.staged.is_some()).count()
    }

    fn row(&self) -> Option<&Row> {
        self.rows.get(self.cursor)
    }

    /// A refresh brought a new version of the ticket. Staged rows whose conflict changed or
    /// went away are marked and cleared (ui.md section 6.4). Returns the toasts. `own` is true
    /// after this app's own write: a conflict that went away was resolved by that write, not
    /// elsewhere.
    pub fn update(&mut self, new: TicketDetail, own: bool) -> Vec<String> {
        let mut notes = Vec::new();
        let selected = self.row().map(|r| r.c.id.clone());
        let mut rows = Vec::new();
        for c in &new.conflicts {
            let old = self.rows.iter().find(|r| r.c.id == c.id);
            let mut row = Row {
                c: c.clone(),
                staged: None,
                changed: false,
                draft: None,
            };
            if let Some(old) = old {
                row.draft = old.draft.clone();
                row.changed = old.changed;
                row.staged = old.staged.clone();
                if old.staged.is_some() && old.c != *c {
                    row.staged = None;
                    row.changed = true;
                    notes.push(format!("{} changed; its choice was cleared", c.id));
                }
            }
            rows.push(row);
        }
        for old in &self.rows {
            if !own && old.staged.is_some() && !new.conflicts.iter().any(|c| c.id == old.c.id) {
                notes.push(format!(
                    "{} was resolved elsewhere; its choice was cleared",
                    old.c.id
                ));
            }
        }
        // A new conflict on a staged field touches that row too.
        for c in &new.conflicts {
            if self.rows.iter().any(|r| r.c.id == c.id) {
                continue;
            }
            for row in rows.iter_mut() {
                if row.staged.is_some()
                    && row.c.id != c.id
                    && row.c.kind == c.kind
                    && row.c.field == c.field
                {
                    row.staged = None;
                    row.changed = true;
                    notes.push(format!(
                        "a new conflict {} touches {}; its choice was cleared",
                        c.id, row.c.id
                    ));
                }
            }
        }
        self.cursor = selected
            .and_then(|id| rows.iter().position(|r| r.c.id == id))
            .unwrap_or(self.cursor)
            .min(rows.len().saturating_sub(1));
        self.rows = rows;
        self.detail = new;
        notes
    }

    /// The update that saving writes, and the lines of the confirmation (ui.md section 6.4).
    pub fn plan(&self) -> (TicketUpdate, Vec<String>) {
        let mut u = TicketUpdate::new(self.ticket.clone());
        let mut ops: Vec<String> = Vec::new();
        let mut resolves: Vec<String> = Vec::new();
        let deleting = self.rows.iter().any(|r| r.staged == Some(Staged::Delete));
        if deleting {
            u.deleted = Some(true);
            ops.push("set deleted = true".into());
        }
        for r in &self.rows {
            let c = &r.c;
            let Some(st) = &r.staged else { continue };
            let choice = match st {
                Staged::Keep => ResolveChoice::Keep,
                Staged::Dismiss => ResolveChoice::Dismiss,
                Staged::Pick(i) => {
                    let x = &c.candidates[*i];
                    match c.kind {
                        ConflictKind::Field => {
                            if x.value != c.now {
                                ops.push(format!(
                                    "set {} = {}",
                                    row_name(c),
                                    x.value.as_ref().map_or("null".into(), text::json)
                                ));
                            }
                        }
                        ConflictKind::Desc => {
                            let now = c.desc.as_ref().map(|d| d.now.as_str());
                            if x.text.as_deref() != now {
                                ops.push(format!(
                                    "desc: the text of {} ({}, {})",
                                    label_text(*i),
                                    side_word(c, *i),
                                    text::count(
                                        x.text.as_deref().unwrap_or("").lines().count(),
                                        "line",
                                        "lines"
                                    )
                                ));
                            }
                        }
                        ConflictKind::Delete if !deleting => {
                            if x.deletes && !c.deleted_now {
                                ops.push("set deleted = true".into());
                            } else if !x.deletes && c.deleted_now {
                                ops.push("set deleted = false".into());
                            }
                        }
                        _ => {}
                    }
                    ResolveChoice::Pick(label(*i))
                }
                Staged::Value(v) => {
                    set_field(&mut u, &row_name(c), v.clone());
                    ops.push(format!("set {} = {}", row_name(c), text::json(v)));
                    ResolveChoice::Edit
                }
                Staged::Text(t) => {
                    u.description = Some(DescriptionEdit {
                        base: self.detail.description_head.clone(),
                        text: t.clone(),
                    });
                    ops.push(format!(
                        "desc: the edited text ({})",
                        text::count(t.lines().count(), "line", "lines")
                    ));
                    ResolveChoice::Edit
                }
                Staged::Set(name, v) => {
                    set_field(&mut u, name, v.clone());
                    ops.push(format!("set {name} = {}", text::json(v)));
                    ResolveChoice::Edit
                }
                // Deleting satisfies `edit` for every kind but a claim, which can only be kept
                // or dismissed (mcp.md section 3.7: `edit` is `E_CHOICE`).
                Staged::Delete if c.kind == ConflictKind::Claim => ResolveChoice::Keep,
                Staged::Delete => ResolveChoice::Edit,
                Staged::Release => {
                    u.release_force = true;
                    ops.push("release (force)".into());
                    ResolveChoice::Keep
                }
            };
            if c.kind == ConflictKind::Cycle {
                continue; // a cycle is never resolved by a resolve op
            }
            let word = match choice {
                ResolveChoice::Pick(l) => resolve_word(c, index_of(l)),
                other => other.word(),
            };
            resolves.push(format!("resolve {} ({word})", c.id));
            u.resolutions.push(Resolution {
                conflict: c.id.clone(),
                choice,
            });
        }
        ops.extend(resolves);
        (u, ops)
    }
}

/// Sets a field of an update by name.
fn set_field(u: &mut TicketUpdate, name: &str, v: Value) {
    match name {
        "title" => u.title = v.as_str().map(str::to_string),
        "status" => u.status = v.as_str().map(str::to_string),
        "priority" => u.priority = v.as_u64().map(|p| p.min(4) as u8),
        "assignee" => u.assignee = Some(v.as_str().map(str::to_string)),
        "type" => u.ticket_type = v.as_str().map(str::to_string),
        "deleted" => u.deleted = v.as_bool(),
        other => {
            u.fields.insert(other.to_string(), v);
        }
    }
}

/// Parses a value typed for a field, by the field's rules (format.md section 7).
fn parse_value(field: &str, input: &str) -> Result<Value, String> {
    let s = input.trim();
    match field {
        "priority" => match s.trim_start_matches('p').parse::<u8>() {
            Ok(p) if p <= 4 => Ok(Value::from(p)),
            _ => Err("a priority is 0 to 4".into()),
        },
        "title" if s.is_empty() => Err("a title can't be empty".into()),
        "title" | "status" | "type" => Ok(Value::String(s.to_string())),
        "assignee" if s.is_empty() => Ok(Value::Null),
        "assignee" => Ok(Value::String(s.to_string())),
        "deleted" => match s {
            "true" | "yes" => Ok(Value::Bool(true)),
            "false" | "no" => Ok(Value::Bool(false)),
            _ => Err("deleted is true or false".into()),
        },
        _ => Ok(serde_json::from_str(s).unwrap_or_else(|_| Value::String(s.to_string()))),
    }
}

impl<B: UiBackend> App<B> {
    fn review(&self) -> Option<&ReviewState> {
        match self.stack.last() {
            Some(Screen::Review(r)) => Some(r),
            _ => None,
        }
    }

    pub(crate) fn review_mut(&mut self) -> Option<&mut ReviewState> {
        match self.stack.last_mut() {
            Some(Screen::Review(r)) => Some(r),
            _ => None,
        }
    }

    /// Stages a choice on the selected row.
    fn stage(&mut self, st: Staged) {
        if let Some(r) = self.review_mut()
            && let Some(row) = r.rows.get_mut(r.cursor)
        {
            row.staged = Some(st);
            row.changed = false;
        }
    }

    /// `]` and `[`: the next or previous ticket with conflicts.
    pub(crate) fn review_step(&mut self, step: isize) {
        let list = self.review_tickets();
        let cur = self.review().map(|r| r.ticket.clone());
        let i = cur.and_then(|t| list.iter().position(|x| *x == t));
        let next = match i {
            Some(i) => i as isize + step,
            None if step > 0 => 0,
            None => list.len() as isize - 1,
        };
        if next < 0 || next >= list.len() as isize {
            return self.say(if step > 0 {
                "this is the last ticket with conflicts"
            } else {
                "this is the first ticket with conflicts"
            });
        }
        let t = list[next as usize].clone();
        self.open_review(&t, None);
    }

    pub(crate) fn review_key(&mut self, k: &KeyEvent) -> bool {
        let Some(r) = self.review() else {
            return false;
        };
        let row = r.row().cloned();
        let ticket = r.ticket.clone();
        if keys::up(k) || keys::down(k) {
            let d: isize = if keys::up(k) { -1 } else { 1 };
            if let Some(r) = self.review_mut() {
                let n = r.rows.len();
                r.cursor = (r.cursor as isize + d).clamp(0, n.saturating_sub(1) as isize) as usize;
                r.scroll = 0;
            }
            return true;
        }
        match k.code {
            KeyCode::PageUp | KeyCode::PageDown => {
                if let Some(r) = self.review_mut() {
                    r.scroll = if k.code == KeyCode::PageUp {
                        r.scroll.saturating_sub(5)
                    } else {
                        r.scroll + 5
                    };
                }
                return true;
            }
            KeyCode::Tab | KeyCode::BackTab => {
                if let Some(r) = self.review_mut() {
                    let n = r.rows.len().max(1);
                    r.cursor = if k.code == KeyCode::Tab {
                        (r.cursor + 1) % n
                    } else {
                        (r.cursor + n - 1) % n
                    };
                }
                return true;
            }
            _ => {}
        }
        let Some(c) = ch(k) else {
            return false;
        };
        match c {
            ']' => self.navigate(Nav::Review(1)),
            '[' => self.navigate(Nav::Review(-1)),
            'g' => {
                if let Some(r) = self.review_mut() {
                    r.cursor = 0;
                }
            }
            'G' => {
                if let Some(r) = self.review_mut() {
                    r.cursor = r.rows.len().saturating_sub(1);
                }
            }
            'w' => self.open_save(),
            'M' => {
                if let Some(r) = self.review_mut() {
                    for row in &mut r.rows {
                        row.staged = match row.c.kind {
                            ConflictKind::Cycle => row.staged.take(),
                            ConflictKind::Claim => Some(Staged::Dismiss),
                            _ => Some(Staged::Keep),
                        };
                        row.changed = false;
                    }
                }
            }
            'D' => {
                if let Some(r) = self.review_mut() {
                    for row in &mut r.rows {
                        row.staged = Some(Staged::Delete);
                        row.changed = false;
                    }
                }
            }
            _ => {
                let Some(row) = row else {
                    return false;
                };
                return self.row_key(c, &ticket, &row);
            }
        }
        true
    }

    /// A key on the selected row.
    fn row_key(&mut self, key: char, ticket: &str, row: &Row) -> bool {
        let c = &row.c;
        let refuse_pick = match c.kind {
            ConflictKind::Claim => Some(
                "a claim can't be written on another actor's behalf: m dismisses, f force-releases",
            ),
            ConflictKind::Create => Some(
                "splitting a collided ID is deferred in v1 (mcp.md 3.7): m keeps one ticket, e edits it",
            ),
            ConflictKind::Cycle => Some("x removes a dependency to break the loop"),
            _ => None,
        };
        match key {
            'o' | 't' | '1'..='9' => {
                if let Some(why) = refuse_pick {
                    self.say(why);
                    return true;
                }
                let pick = match key {
                    'o' => single(c, true),
                    't' => single(c, false),
                    d => {
                        let n = (d as u8 - b'0') as usize;
                        if n <= c.candidates.len() {
                            Ok(n - 1)
                        } else {
                            Err(format!(
                                "there {} only {}",
                                if c.candidates.len() == 1 { "is" } else { "are" },
                                text::count(c.candidates.len(), "candidate", "candidates")
                            ))
                        }
                    }
                };
                match pick {
                    // A pick names its candidate with one letter: past `z` it would name
                    // another one.
                    Ok(i) if i >= PICKABLE => self.say(format!(
                        "candidate {l} has no one-letter label here: use matyan resolve {} --pick {l}",
                        c.id,
                        l = label_text(i)
                    )),
                    Ok(i) => {
                        if c.kind == ConflictKind::Field
                            && c.field.as_deref() == Some("status")
                            && let Some(s) = c.candidates[i].value.as_ref().and_then(Value::as_str)
                            && self.refuse_human_only(s)
                        {
                            return true;
                        }
                        self.stage(Staged::Pick(i));
                    }
                    Err(why) => self.say(why),
                }
            }
            'm' => match c.kind {
                ConflictKind::Cycle => {
                    self.say("a cycle can't be kept: x removes a dependency to break the loop")
                }
                ConflictKind::Claim => self.stage(Staged::Dismiss),
                _ => self.stage(Staged::Keep),
            },
            'u' => {
                if let Some(r) = self.review_mut()
                    && let Some(row) = r.rows.get_mut(r.cursor)
                {
                    row.staged = None;
                }
            }
            'f' => {
                if c.kind == ConflictKind::Claim {
                    self.stage(Staged::Release);
                } else {
                    self.say("f force-releases a claim: it applies to claim conflicts");
                }
            }
            'x' => {
                if c.kind == ConflictKind::Cycle {
                    if !self.refuse_read_only() {
                        self.overlay = Some(Overlay::CycleDeps(CycleDeps {
                            edges: c.cycle.clone(),
                            cursor: 0,
                        }));
                    }
                } else {
                    self.say("x removes a dependency: it applies to cycle conflicts");
                }
            }
            'v' => {
                if c.kind == ConflictKind::Desc {
                    if let Some(r) = self.review_mut() {
                        r.view = match r.view {
                            DescView::SideBySide => DescView::Markers,
                            DescView::Markers => DescView::Diff,
                            DescView::Diff => DescView::SideBySide,
                        };
                        r.scroll = 0;
                    }
                } else {
                    self.say("v switches the view of a description conflict");
                }
            }
            'e' => self.edit_row(ticket, row),
            _ => return false,
        }
        true
    }

    /// `e` on a row.
    fn edit_row(&mut self, ticket: &str, row: &Row) {
        let c = &row.c;
        match c.kind {
            ConflictKind::Field => {
                let current = match &row.staged {
                    Some(Staged::Value(v)) => v.clone(),
                    _ => c.now.clone().unwrap_or(Value::Null),
                };
                let shown = match &current {
                    Value::Null => String::new(),
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                self.overlay = Some(Overlay::Prompt(Prompt {
                    title: format!("{ticket}: {}", row_name(c)),
                    label: format!("New value of {} (resolves {})", row_name(c), c.id),
                    input: LineInput::new(&shown),
                    purpose: PromptPurpose::ConflictValue {
                        conflict: c.id.clone(),
                    },
                }));
            }
            ConflictKind::Desc => {
                let text = match &row.draft {
                    Some(d) => d.clone(),
                    None => app_marker_text(c),
                };
                self.open_editor(
                    text,
                    "md",
                    EditPurpose::ConflictText {
                        ticket: ticket.to_string(),
                        conflict: c.id.clone(),
                    },
                );
            }
            ConflictKind::Delete | ConflictKind::Create => {
                let initial = if c.kind == ConflictKind::Delete {
                    format!("deleted = {}", !c.deleted_now)
                } else {
                    String::new()
                };
                self.overlay = Some(Overlay::Prompt(Prompt {
                    title: format!("{ticket}: {}", row_name(c)),
                    label: "Set a field: <name> = <value>".into(),
                    input: LineInput::new(&initial),
                    purpose: PromptPurpose::ConflictSet {
                        conflict: c.id.clone(),
                    },
                }));
            }
            ConflictKind::Claim => {
                self.say("a claim can't be edited: m dismisses, f force-releases")
            }
            ConflictKind::Cycle => self.say("x removes a dependency to break the loop"),
        }
    }

    /// The editor returned the text of a description conflict.
    pub(crate) fn review_text_edited(&mut self, ticket: &str, conflict: &str, edited: String) {
        let markers = diff3::has_markers(&edited);
        let Some(r) = self.review_mut().filter(|r| r.ticket == ticket) else {
            return;
        };
        let Some(row) = r.rows.iter_mut().find(|row| row.c.id == conflict) else {
            return;
        };
        row.draft = Some(edited.clone());
        if markers {
            self.say("the text still has conflict markers; e edits it again");
        } else {
            row.staged = Some(Staged::Text(edited));
            row.changed = false;
        }
    }

    /// The prompt of `e` on a field returned a value.
    pub(crate) fn review_value_entered(&mut self, conflict: &str, input: &str, set: bool) {
        let Some(row) = self
            .review()
            .and_then(|r| r.rows.iter().find(|row| row.c.id == conflict))
            .cloned()
        else {
            return;
        };
        let (field, raw) = if set {
            match input.split_once('=') {
                Some((f, v)) => (f.trim().to_string(), v.trim().to_string()),
                None => return self.say("write <name> = <value>"),
            }
        } else {
            (row_name(&row.c), input.to_string())
        };
        if field.is_empty() {
            return self.say("write <name> = <value>");
        }
        let v = match parse_value(&field, &raw) {
            Ok(v) => v,
            Err(e) => return self.say(e),
        };
        if field == "status"
            && let Some(s) = v.as_str()
        {
            if !self.snap.settings.is_known_status(s) {
                return self.say(format!(
                    "unknown status {s}; the statuses are {}",
                    self.status_names().join(", ")
                ));
            }
            if self.refuse_human_only(s) {
                return;
            }
        }
        if let Some(r) = self.review_mut()
            && let Some(row) = r.rows.iter_mut().find(|row| row.c.id == conflict)
        {
            row.staged = Some(if set {
                Staged::Set(field, v)
            } else {
                Staged::Value(v)
            });
            row.changed = false;
        }
    }

    /// `w`: the confirmation of ui.md section 6.4.
    fn open_save(&mut self) {
        let Some(r) = self.review() else { return };
        if r.staged_count() == 0 {
            return self.say("nothing staged: choose with o, t, 1-9, m, e or D first");
        }
        let ticket = r.ticket.clone();
        let (update, lines) = r.plan();
        if self.refuse_read_only() {
            return;
        }
        self.overlay = Some(Overlay::Save(Save {
            ticket,
            lines,
            update,
        }));
    }

    /// The save was confirmed: write one change, then go to the next ticket with conflicts.
    pub(crate) fn save_review(&mut self, save: Save) {
        // The box lists every op that will be written (ui.md section 6.4). A refresh while it
        // was open can clear a staged choice (a new conflict on its field, a resolution made
        // elsewhere): then the list is stale, and nothing is written.
        let current = self
            .review()
            .filter(|r| r.ticket == save.ticket)
            .map(ReviewState::plan);
        if current.is_none_or(|(u, lines)| u != save.update || lines != save.lines) {
            return self.say(
                "the conflicts changed while the save box was open: check the choices, then press w again",
            );
        }
        let update = save.update;
        let ticket = update.id.clone();
        let before = self.review_tickets();
        if !self.write_update(update) {
            return;
        }
        if let Some(r) = self.review_mut() {
            for row in &mut r.rows {
                row.staged = None;
            }
        }
        let still = self
            .review()
            .is_some_and(|r| r.ticket == ticket && !r.rows.is_empty());
        if still {
            return;
        }
        let after = self.review_tickets();
        let pos = before.iter().position(|t| *t == ticket).unwrap_or(0);
        let next = before[pos..]
            .iter()
            .chain(before[..pos].iter())
            .find(|t| after.contains(t))
            .cloned();
        match next {
            Some(t) => self.open_review(&t, None),
            None => {
                if matches!(self.stack.last(), Some(Screen::Review(_))) {
                    self.stack.pop();
                }
                self.say("no more conflicts");
            }
        }
    }
}

// ------------------------------------------------------------------ rendering

/// The NOW column: which side stands now, or what the state is.
fn now_word(c: &ConflictInfo) -> String {
    match c.kind {
        ConflictKind::Field => {
            let hit = c
                .candidates
                .iter()
                .enumerate()
                .rev()
                .find(|(_, x)| x.value.is_some() && x.value == c.now);
            match hit {
                Some((i, _)) => side_word(c, i),
                None => c.now.as_ref().map_or("(none)".into(), text::value),
            }
        }
        // The description after a desc conflict is merge3's result: merged, even where it
        // has one side's text.
        ConflictKind::Desc => "merged".into(),
        ConflictKind::Delete => {
            if c.deleted_now {
                "deleted".into()
            } else {
                "restored".into()
            }
        }
        ConflictKind::Claim => c.result.map_or("-".into(), |i| side_word(c, i)),
        ConflictKind::Create => "one".into(),
        ConflictKind::Cycle => "loop".into(),
    }
}

fn cell(c: &ConflictInfo, i: usize, tz: i32) -> String {
    let Some(x) = c.candidates.get(i) else {
        return String::new();
    };
    match c.kind {
        ConflictKind::Field => x.value.as_ref().map_or("?".into(), text::value),
        ConflictKind::Desc => format!("edited {}", text::time(x.hlc.wall_ms, tz)),
        ConflictKind::Delete => {
            if x.deletes {
                "delete".into()
            } else {
                format!("edit {}", x.summary)
            }
        }
        ConflictKind::Claim => format!("claimed {}", text::time(x.hlc.wall_ms, tz)),
        ConflictKind::Create => format!("created {}", text::time(x.hlc.wall_ms, tz)),
        ConflictKind::Cycle => String::new(),
    }
}

/// The two candidates shown in the OURS and THEIRS columns.
fn pair(c: &ConflictInfo) -> (usize, usize) {
    if has_local(c) {
        let o = c.candidates.iter().position(|x| x.ours).unwrap_or(0);
        let t = c.candidates.iter().position(|x| !x.ours).unwrap_or(1);
        (o, t)
    } else {
        (0, 1)
    }
}

fn choice_word(row: &Row) -> String {
    if row.changed && row.staged.is_none() {
        return "changed".into();
    }
    let c = &row.c;
    match &row.staged {
        None => "-".into(),
        Some(Staged::Keep) => "keep".into(),
        Some(Staged::Dismiss) => "dismiss".into(),
        Some(Staged::Pick(i)) => {
            if has_local(c) {
                side_word(c, *i)
            } else {
                label_text(*i)
            }
        }
        Some(Staged::Value(_)) | Some(Staged::Text(_)) | Some(Staged::Set(..)) => "edit".into(),
        Some(Staged::Delete) => "delete".into(),
        Some(Staged::Release) => "release".into(),
    }
}

/// The words of a staged choice for the lower pane: `ours (set status = in_progress)`.
fn staged_words(row: &Row) -> String {
    let c = &row.c;
    match &row.staged {
        None if row.changed => "nothing; the conflict changed, choose again".into(),
        None => "nothing".into(),
        Some(Staged::Keep) => "keep merged (resolve only)".into(),
        Some(Staged::Dismiss) => "dismiss (resolve only)".into(),
        Some(Staged::Pick(i)) => {
            let x = &c.candidates[*i];
            match c.kind {
                ConflictKind::Field => format!(
                    "{} (set {} = {})",
                    side_word(c, *i),
                    row_name(c),
                    x.value.as_ref().map_or("?".into(), text::value)
                ),
                _ => format!("{} ({})", side_word(c, *i), label_text(*i)),
            }
        }
        Some(Staged::Value(v)) => format!("edit (set {} = {})", row_name(c), text::value(v)),
        Some(Staged::Text(_)) => "edit (the edited text)".into(),
        Some(Staged::Set(f, v)) => format!("edit (set {f} = {})", text::value(v)),
        Some(Staged::Delete) => "delete the ticket".into(),
        Some(Staged::Release) => "force-release the claim".into(),
    }
}

/// The title bar of the review: left and right parts.
pub(crate) fn title<B: UiBackend>(app: &App<B>, r: &ReviewState) -> (String, String) {
    let list = app.review_tickets();
    let pos = list
        .iter()
        .position(|t| *t == r.ticket)
        .map_or("-".to_string(), |i| (i + 1).to_string());
    (
        format!(
            "CONFLICTS  {} {}",
            r.ticket,
            text::clean(&r.detail.summary.title)
        ),
        format!("ticket {pos}/{}", list.len()),
    )
}

/// The review's part of the status bar.
pub(crate) fn status_segment(r: &ReviewState) -> String {
    if let Some(row) = r.row()
        && row.c.kind == ConflictKind::Desc
    {
        let later = row
            .c
            .result
            .unwrap_or(row.c.candidates.len().saturating_sub(1));
        return format!(
            "! overlapping hunk; the text now has {} (the later edit)",
            side_word(&row.c, later)
        );
    }
    let staged = r.staged_count();
    let s = if staged == 0 {
        "nothing staged".to_string()
    } else {
        format!(
            "{} staged, not saved",
            text::count(staged, "choice", "choices")
        )
    };
    format!(
        "{} on this ticket; {s}",
        text::count(r.rows.len(), "conflict", "conflicts")
    )
}

/// The key hints of the selected row.
pub(crate) fn hints(r: &ReviewState) -> String {
    let Some(row) = r.row() else {
        return "] next  [ previous  Esc back".into();
    };
    let c = &row.c;
    let ot = |c: &ConflictInfo| {
        if has_local(c) {
            "o ours  t theirs".to_string()
        } else {
            format!("1 {}  2 {}", side_word(c, 0), side_word(c, 1))
        }
    };
    match c.kind {
        ConflictKind::Field => format!(
            "{}  m keep merged  e edit  D delete  u undo  w save  ] next",
            ot(c)
        ),
        ConflictKind::Desc => {
            "v view: side by side > merged with markers > diff against the base".into()
        }
        ConflictKind::Delete => {
            let d = c.candidates.iter().position(|x| x.deletes).unwrap_or(0);
            let e = c.candidates.iter().position(|x| !x.deletes).unwrap_or(1);
            let key = |i: usize| {
                if has_local(c) {
                    if c.candidates[i].ours { "o" } else { "t" }.to_string()
                } else {
                    (i + 1).to_string()
                }
            };
            format!(
                "{} keep deleted ({})  {} restore ({})  e edit  m keep  Esc back",
                key(d),
                side_word(c, d),
                key(e),
                side_word(c, e)
            )
        }
        ConflictKind::Claim => {
            "m dismiss  f force-release  u undo  w save  ] next  Esc back".into()
        }
        ConflictKind::Create => {
            "m keep as one ticket  e edit  D delete  u undo  w save  ] next".into()
        }
        ConflictKind::Cycle => "x remove a dependency  ] next  [ previous  Esc back".into(),
    }
}

pub(crate) fn render<B: UiBackend>(app: &App<B>, r: &ReviewState, buf: &mut Buffer, area: Rect) {
    if area.height < 4 || area.width < 20 {
        return;
    }
    let x0 = area.x;
    let w = area.width;
    let iw = usize::from(w - 2);
    let bottom = area.bottom() - 1;
    let mut y = area.y;
    draw::vline(buf, x0, area.y + 1, bottom);
    draw::vline(buf, x0 + w - 1, area.y + 1, bottom);
    draw::hline(buf, x0, y, w, "┌", "┐", "┬", &[], None);
    y += 1;
    if r.rows.is_empty() {
        draw::put(
            buf,
            x0 + 2,
            y,
            "no unresolved conflicts on this ticket",
            w - 3,
            Style::default(),
        );
        draw::hline(buf, x0, bottom, w, "└", "┘", "┴", &[], None);
        draw::vline(buf, x0, area.y + 1, bottom);
        draw::vline(buf, x0 + w - 1, area.y + 1, bottom);
        return;
    }
    let sel = &r.rows[r.cursor.min(r.rows.len() - 1)];
    // The upper pane.
    let (fw, nw, cw_min) = (13usize, 9usize, 10usize);
    let side_w = (iw.saturating_sub(3 + fw + nw + cw_min) / 2).max(8);
    let cw = iw.saturating_sub(3 + fw + 2 * side_w + nw).max(1);
    let (o, t) = pair(&sel.c);
    let head = |i: usize, word: &str| {
        let m = sel
            .c
            .candidates
            .get(i)
            .map_or(String::new(), |x| x.machine.clone());
        if has_local(&sel.c) {
            format!("{word} ({m})")
        } else {
            format!("{} ({m})", i + 1)
        }
    };
    let col = |s: &str, w: usize| text::pad(&text::truncate(s, w.saturating_sub(1)), w);
    let header = format!(
        "   {}{}{}{}{}",
        col("FIELD", fw),
        col(&head(o, "OURS"), side_w),
        col(&head(t, "THEIRS"), side_w),
        col("NOW", nw),
        col("CHOICE", cw)
    );
    draw::put(buf, x0 + 1, y, &header, w - 2, style::bold());
    y += 1;
    // How many rows fit: leave at least 3 lines for the lower pane.
    let room = usize::from(bottom.saturating_sub(y))
        .saturating_sub(4)
        .max(1);
    let start = r.cursor.saturating_sub(room.saturating_sub(1));
    for (i, row) in r.rows.iter().enumerate().skip(start).take(room) {
        let c = &row.c;
        let (a, b) = pair(c);
        let mut theirs = cell(c, b, app.tz);
        if c.candidates.len() > 2 {
            theirs.push_str(&format!(" +{}", c.candidates.len() - 2));
        }
        let ours = if c.kind == ConflictKind::Cycle {
            crate::inbox::cycle_path(c)
        } else {
            cell(c, a, app.tz)
        };
        let marker = if i == r.cursor { " > " } else { "   " };
        let line = format!(
            "{marker}{}{}{}{}{}",
            col(&row_name(c), fw),
            col(&ours, side_w),
            col(&theirs, side_w),
            col(&now_word(c), nw),
            col(&choice_word(row), cw)
        );
        let st = if i == r.cursor {
            style::bold()
        } else {
            Style::default()
        };
        draw::put(buf, x0 + 1, y, &line, w - 2, st);
        if row.changed && row.staged.is_none() {
            let cx = x0 + 1 + (3 + fw + 2 * side_w + nw) as u16;
            draw::restyle(buf, cx, y, cw as u16, style::yellow());
        }
        y += 1;
    }
    // The lower pane.
    let lower = Rect {
        x: x0,
        y,
        width: w,
        height: area.bottom() - y,
    };
    match sel.c.kind {
        ConflictKind::Desc => render_desc(app, r, sel, buf, lower),
        _ => render_candidates(app, r, sel, buf, lower),
    }
}

/// The candidate list of a field, claim, create, delete or cycle row.
fn render_candidates<B: UiBackend>(
    app: &App<B>,
    r: &ReviewState,
    row: &Row,
    buf: &mut Buffer,
    area: Rect,
) {
    let c = &row.c;
    let (x0, w) = (area.x, area.width);
    let bottom = area.bottom() - 1;
    let title = if c.kind == ConflictKind::Delete {
        format!("{}: deleted on one side, edited on the other", c.ticket)
    } else {
        row_name(c)
    };
    draw::hline(buf, x0, area.y, w, "├", "┤", "┼", &[], Some(&title));
    let mut lines: Vec<(String, Style)> = Vec::new();
    match c.kind {
        ConflictKind::Cycle => {
            lines.push((
                format!("loop: {}", crate::inbox::cycle_path(c)),
                Style::default(),
            ));
            lines.push((
                "x lists its dependencies; removing one breaks the loop.".into(),
                Style::default(),
            ));
        }
        _ => {
            let sides: Vec<String> = (0..c.candidates.len()).map(|i| side_word(c, i)).collect();
            let sw = sides
                .iter()
                .map(|s| text::width(s))
                .max()
                .unwrap_or(6)
                .max(6);
            let values: Vec<String> = c
                .candidates
                .iter()
                .map(|x| match c.kind {
                    ConflictKind::Field => x.value.as_ref().map_or("?".into(), text::value),
                    ConflictKind::Delete => if x.deletes { "delete" } else { "edit" }.into(),
                    ConflictKind::Claim => "claim".into(),
                    _ => "create".into(),
                })
                .collect();
            let vw = values.iter().map(|v| text::width(v)).max().unwrap_or(1);
            for (i, x) in c.candidates.iter().enumerate() {
                let is_now = match c.kind {
                    ConflictKind::Field => now_word(c) == sides[i] && x.value == c.now,
                    ConflictKind::Delete => x.deletes && c.deleted_now,
                    _ => c.result == Some(i),
                };
                let mut tail = String::new();
                // What an edit of a delete conflict touched; what a creation or claim did.
                let shows_summary = (c.kind == ConflictKind::Delete && !x.deletes)
                    || (matches!(c.kind, ConflictKind::Create | ConflictKind::Claim)
                        && !x.summary.is_empty());
                if shows_summary {
                    tail.push_str(&format!("  {}", x.summary));
                }
                if is_now {
                    tail.push_str("  <- now");
                }
                lines.push((
                    format!(
                        "{}  {}  {}  {}  {}{tail}",
                        label_text(i),
                        text::pad_min(&sides[i], sw),
                        text::pad_min(&values[i], vw),
                        text::pad_min(&x.actor, 25),
                        text::month_day_time(x.hlc.wall_ms, app.tz),
                    ),
                    Style::default(),
                ));
            }
            if c.kind != ConflictKind::Delete {
                let now = match c.kind {
                    ConflictKind::Field => {
                        let later = c.result.unwrap_or(c.candidates.len().saturating_sub(1));
                        if c.candidates.get(later).is_some_and(|x| x.value == c.now) {
                            format!("now: {}, the later write.", side_word(c, later))
                        } else {
                            format!(
                                "now: {}.",
                                c.now.as_ref().map_or("(none)".into(), text::value)
                            )
                        }
                    }
                    ConflictKind::Claim => format!("now: held by {}.", now_word(c)),
                    _ => "now: one ticket.".into(),
                };
                lines.push((
                    format!("{now} Staged: {}.", staged_words(row)),
                    Style::default(),
                ));
            }
        }
    }
    for (y, (l, st)) in (area.y + 1..bottom).zip(lines.iter().skip(r.scroll)) {
        draw::put(buf, x0 + 2, y, l, w - 3, *st);
    }
    draw::hline(buf, x0, bottom, w, "└", "┘", "┴", &[], None);
    draw::vline(buf, x0, area.y + 1, bottom);
    draw::vline(buf, x0 + w - 1, area.y + 1, bottom);
}

/// One drawn line of a description pane: the text and whether it is in an overlapping hunk
/// (or, in the diff view, its diff mark).
type PaneLine = (String, char);

fn wrap_into(out: &mut Vec<PaneLine>, line: &str, mark: char, w: usize) {
    let line = line.strip_suffix('\n').unwrap_or(line);
    for l in text::wrap(line, w) {
        out.push((l, mark));
    }
}

/// The two texts side by side, hunk by hunk (ui.md section 6.3).
fn side_by_side(base: &str, a: &str, b: &str, w: usize) -> (Vec<PaneLine>, Vec<PaneLine>) {
    let (mut left, mut right) = (Vec::new(), Vec::new());
    for chunk in diff3::chunks(base, a, b) {
        match chunk {
            Chunk::Stable(ls) => {
                for l in ls {
                    wrap_into(&mut left, l, ' ', w);
                    wrap_into(&mut right, l, ' ', w);
                }
            }
            Chunk::Changed {
                a: ca,
                b: cb,
                overlap,
                ..
            } => {
                let m = if overlap { '!' } else { ' ' };
                for l in ca {
                    wrap_into(&mut left, l, m, w);
                }
                for l in cb {
                    wrap_into(&mut right, l, m, w);
                }
            }
        }
        let n = left.len().max(right.len());
        left.resize(n, (String::new(), ' '));
        right.resize(n, (String::new(), ' '));
    }
    (left, right)
}

fn diff_lines(base: &str, side: &str, w: usize) -> Vec<PaneLine> {
    let mut out = Vec::new();
    for d in diff3::diff(base, side) {
        match d {
            DiffLine::Same(l) => wrap_into(&mut out, l, ' ', w),
            DiffLine::Removed(l) => wrap_into(&mut out, l, '-', w),
            DiffLine::Added(l) => wrap_into(&mut out, l, '+', w),
        }
    }
    out
}

fn mark_style(m: char) -> Style {
    match m {
        '!' => style::marker(),
        '+' => style::added(),
        '-' => style::removed(),
        _ => Style::default(),
    }
}

/// Draws pane lines right of the border at `x`, in a pane `inner` cells wide: padding, the
/// mark, a space, then the text, with one cell of padding on the right.
fn draw_pane(buf: &mut Buffer, x: u16, y: u16, inner: u16, lines: &[PaneLine]) {
    for (k, (l, m)) in lines.iter().enumerate() {
        let st = mark_style(*m);
        draw::put(buf, x + 2, y + k as u16, &m.to_string(), 1, st);
        draw::put(buf, x + 4, y + k as u16, l, inner.saturating_sub(4), st);
    }
}

/// The lower pane of a description conflict, in the current view.
fn render_desc<B: UiBackend>(
    app: &App<B>,
    r: &ReviewState,
    row: &Row,
    buf: &mut Buffer,
    area: Rect,
) {
    let c = &row.c;
    let (x0, w) = (area.x, area.width);
    let bottom = area.bottom() - 1;
    let h = usize::from(bottom.saturating_sub(area.y + 1));
    let base = c.desc.as_ref().map_or("", |d| d.base.as_str());
    let (li, ri) = pair(c);
    let text_of = |i: usize| {
        c.candidates
            .get(i)
            .and_then(|x| x.text.as_deref())
            .unwrap_or("")
    };
    let label_of = |i: usize| {
        let Some(x) = c.candidates.get(i) else {
            return String::new();
        };
        let side = side_word(c, i);
        let side = if has_local(c) {
            side.to_uppercase()
        } else {
            (i + 1).to_string()
        };
        format!(
            "{side} ({} {})",
            x.machine,
            text::time(x.hlc.wall_ms, app.tz)
        )
    };
    match r.view {
        DescView::Markers => {
            draw::hline(
                buf,
                x0,
                area.y,
                w,
                "├",
                "┤",
                "┼",
                &[],
                Some("description: merged with markers"),
            );
            let marked = app_marker_text(c);
            let mut lines: Vec<PaneLine> = Vec::new();
            let mut inside = false;
            for l in marked.split_inclusive('\n') {
                if l.starts_with("<<<<<<<") {
                    inside = true;
                }
                let m = if inside { '!' } else { ' ' };
                if l.starts_with(">>>>>>>") {
                    inside = false;
                }
                wrap_into(&mut lines, l, m, usize::from(w).saturating_sub(6));
            }
            let shown: Vec<PaneLine> = lines.into_iter().skip(r.scroll).take(h).collect();
            draw_pane(buf, x0, area.y + 1, w - 2, &shown);
            draw::hline(buf, x0, bottom, w, "└", "┘", "┴", &[], None);
            draw::vline(buf, x0, area.y + 1, bottom);
            draw::vline(buf, x0 + w - 1, area.y + 1, bottom);
        }
        DescView::SideBySide | DescView::Diff => {
            let lw = (w - 3) / 2;
            let mid = x0 + 1 + lw;
            let pw = usize::from(lw).saturating_sub(4);
            let rw = w - 3 - lw;
            let (left, right, lt, rt) = if r.view == DescView::SideBySide {
                let (l, rr) = side_by_side(base, text_of(li), text_of(ri), pw);
                (
                    l,
                    rr,
                    format!("description: {}", label_of(li)),
                    label_of(ri),
                )
            } else {
                (
                    diff_lines(base, text_of(li), pw),
                    diff_lines(base, text_of(ri), usize::from(rw).saturating_sub(4)),
                    format!("description: {} vs base", label_of(li)),
                    format!("{} vs base", label_of(ri)),
                )
            };
            draw::hline(buf, x0, area.y, w, "├", "┤", "┬", &[mid], None);
            draw::title_at(buf, x0 + 1, area.y, lw, &lt);
            draw::title_at(buf, mid + 1, area.y, rw, &rt);
            let l: Vec<PaneLine> = left.into_iter().skip(r.scroll).take(h).collect();
            let rr: Vec<PaneLine> = right.into_iter().skip(r.scroll).take(h).collect();
            draw_pane(buf, x0, area.y + 1, lw, &l);
            draw_pane(buf, mid, area.y + 1, rw, &rr);
            draw::hline(buf, x0, bottom, w, "└", "┘", "┴", &[mid], None);
            draw::vline(buf, x0, area.y + 1, bottom);
            draw::vline(buf, mid, area.y + 1, bottom);
            draw::vline(buf, x0 + w - 1, area.y + 1, bottom);
        }
    }
}

/// The text with each overlapping hunk between markers, for `e` and the markers view
/// (cli.md section 6.14).
fn app_marker_text(c: &ConflictInfo) -> String {
    let (Some(a), Some(b)) = (c.candidates.first(), c.candidates.get(1)) else {
        return c.desc.as_ref().map(|d| d.now.clone()).unwrap_or_default();
    };
    let base = c.desc.as_ref().map_or("", |d| d.base.as_str());
    let la = format!("a {} ({})", a.actor, side_word(c, 0));
    let lb = format!("b {} ({})", b.actor, side_word(c, 1));
    diff3::with_markers(
        base,
        a.text.as_deref().unwrap_or(""),
        b.text.as_deref().unwrap_or(""),
        &MarkerLabels { a: &la, b: &lb },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_follow_the_engine() {
        assert_eq!(label(0), 'a');
        assert_eq!(label_text(0), "a");
        assert_eq!(label_text(25), "z");
        assert_eq!(label_text(26), "aa");
        assert_eq!(label_text(27), "ab");
        assert_eq!(label_text(26 + 26 * 26), "aaa");
    }

    #[test]
    fn values_parse_by_field() {
        assert_eq!(parse_value("priority", "p3").unwrap(), Value::from(3));
        assert!(parse_value("priority", "7").is_err());
        assert_eq!(parse_value("assignee", "").unwrap(), Value::Null);
        assert_eq!(parse_value("deleted", "false").unwrap(), Value::Bool(false));
        assert_eq!(parse_value("estimate", "5").unwrap(), Value::from(5));
        assert_eq!(parse_value("estimate", "big").unwrap(), Value::from("big"));
    }
}
