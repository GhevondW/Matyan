//! The board (ui.md section 4): columns by status category, cards, the move menu, filters.

use std::collections::HashSet;

use matyan_core::query::Category;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::App;
use crate::backend::{TicketUpdate, UiBackend};
use crate::dialogs::{Confirm, ConfirmAction, NewForm, Overlay, Prompt, PromptPurpose};
use crate::draw::{self, style};
use crate::input::LineInput;
use crate::keys::{self, ch};
use crate::model::{Snapshot, TicketSummary};
use crate::text;

/// The narrowest board column, borders excluded.
pub const MIN_COL: u16 = 18;

/// The board's cursor and view settings.
#[derive(Debug, Clone, Default)]
pub(crate) struct BoardState {
    /// The cursor's column, as an index into [`Category::ALL`].
    pub cat: usize,
    /// The cursor's row in each column.
    pub rows: [usize; 6],
    /// The ticket at the cursor.
    pub selected: Option<String>,
    /// Show the `DONE` and `CANCELLED` columns (`.`).
    pub show_closed: bool,
    pub filter: Option<Filter>,
}

/// An active filter (`/`).
#[derive(Debug, Clone, Default)]
pub(crate) struct Filter {
    pub text: String,
    /// The tickets that match the filter's words (`matyan search`), if it has words.
    pub found: Option<HashSet<String>>,
}

impl Filter {
    fn tokens(&self) -> impl Iterator<Item = &str> {
        self.text.split_whitespace()
    }

    fn is_word(tok: &str) -> bool {
        !(tok == "!"
            || tok == "?"
            || tok == "deleted"
            || tok.starts_with('@')
            || tok.starts_with("l:")
            || tok.starts_with("t:"))
    }

    /// The search words of the filter.
    pub fn words(&self) -> String {
        self.tokens()
            .filter(|t| Self::is_word(t))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn wants_deleted(&self) -> bool {
        self.tokens().any(|t| t == "deleted")
    }

    fn matches(&self, t: &TicketSummary, me: &str) -> bool {
        let my_name = me
            .split_once('/')
            .map_or(me, |(_, n)| n)
            .split('#')
            .next()
            .unwrap_or("");
        let assigned_to = |who: &str| t.assignee.as_deref().is_some_and(|a| a.starts_with(who));
        self.tokens().all(|tok| match tok {
            "deleted" => true,
            "!" => t.conflicts > 0,
            "?" => t.asks > 0,
            "@me" => {
                t.holder.as_deref() == Some(me)
                    || t.assignee.as_deref() == Some(me)
                    || (!my_name.is_empty() && t.assignee.as_deref() == Some(my_name))
            }
            "@none" => t.holder.is_none() && t.assignee.is_none(),
            _ if tok.starts_with('@') => {
                let who = &tok[1..];
                t.holder.as_deref().is_some_and(|h| h.starts_with(who)) || assigned_to(who)
            }
            _ if tok.starts_with("l:") => t.labels.iter().any(|l| l == &tok[2..]),
            _ if tok.starts_with("t:") => t.ticket_type.as_deref() == Some(&tok[2..]),
            _ => match &self.found {
                Some(found) => found.contains(&t.id),
                None => t.title.to_lowercase().contains(&tok.to_lowercase()),
            },
        })
    }
}

/// The categories shown as columns.
pub(crate) fn visible_categories(show_closed: bool) -> &'static [Category] {
    if show_closed {
        &Category::ALL
    } else {
        &Category::ALL[..4]
    }
}

fn cat_index(c: Category) -> usize {
    Category::ALL.iter().position(|x| *x == c).unwrap_or(0)
}

/// Whether a ticket is on the board under the current filter.
fn on_board(b: &BoardState, snap: &Snapshot, t: &TicketSummary) -> bool {
    let wants_deleted = b.filter.as_ref().is_some_and(Filter::wants_deleted);
    if t.deleted != wants_deleted {
        return false;
    }
    b.filter.as_ref().is_none_or(|f| f.matches(t, &snap.me))
}

/// The tickets of one column, in order.
pub(crate) fn column<'s>(
    b: &BoardState,
    snap: &'s Snapshot,
    cat: Category,
) -> Vec<&'s TicketSummary> {
    snap.tickets
        .iter()
        .filter(|t| t.category == cat && on_board(b, snap, t))
        .collect()
}

impl<B: UiBackend> App<B> {
    /// The ticket at the cursor.
    fn board_ticket(&self) -> Option<&TicketSummary> {
        let cat = Category::ALL[self.board.cat];
        column(&self.board, &self.snap, cat)
            .get(self.board.rows[self.board.cat])
            .copied()
    }

    /// Updates `selected` from the cursor.
    pub(crate) fn board_sync_selected(&mut self) {
        let visible = visible_categories(self.board.show_closed);
        if !visible.contains(&Category::ALL[self.board.cat]) {
            self.board.cat = 0;
        }
        for (i, &cat) in Category::ALL.iter().enumerate() {
            let n = column(&self.board, &self.snap, cat).len();
            self.board.rows[i] = self.board.rows[i].min(n.saturating_sub(1));
        }
        self.board.selected = self.board_ticket().map(|t| t.id.clone());
    }

    /// After a reload: keep the selection by ticket ID. If the selected ticket moved to another
    /// column, the cursor stays where it was and a toast says where it went (ui.md section 9);
    /// after our own write (`follow`) the cursor follows the ticket.
    pub(crate) fn board_after_reload(&mut self, old: &Snapshot, follow: bool) {
        self.rematch_filter();
        if let Some(id) = self.board.selected.clone() {
            let found = Category::ALL.iter().enumerate().find_map(|(i, &cat)| {
                column(&self.board, &self.snap, cat)
                    .iter()
                    .position(|t| t.id == id)
                    .map(|row| (i, row))
            });
            let visible = visible_categories(self.board.show_closed);
            match found {
                Some((i, row))
                    if i == self.board.cat || (follow && visible.contains(&Category::ALL[i])) =>
                {
                    self.board.cat = i;
                    self.board.rows[i] = row;
                }
                Some((i, _)) if !follow => {
                    let was = old.ticket(&id).map(|t| t.category);
                    if was != Some(Category::ALL[i]) {
                        let by = self
                            .snap
                            .ticket(&id)
                            .and_then(|t| t.status_by.clone().or(t.updated_by.clone()))
                            .map(|a| format!(" by {a}"))
                            .unwrap_or_default();
                        self.say(format!(
                            "{id} moved to {}{by}",
                            Category::ALL[i].as_str().to_uppercase()
                        ));
                    }
                }
                _ => {}
            }
        }
        self.board_sync_selected();
    }

    /// Runs the filter's search again (the words match as `matyan search`).
    pub(crate) fn rematch_filter(&mut self) {
        let Some(words) = self.board.filter.as_ref().map(Filter::words) else {
            return;
        };
        let found = if words.is_empty() {
            None
        } else {
            match self.backend.search(&words) {
                Ok(ids) => Some(ids.into_iter().collect()),
                Err(_) => None,
            }
        };
        if let Some(f) = &mut self.board.filter {
            f.found = found;
        }
    }

    pub(crate) fn set_filter(&mut self, text: &str) {
        let text = text.trim();
        self.board.filter = (!text.is_empty()).then(|| Filter {
            text: text.to_string(),
            found: None,
        });
        self.rematch_filter();
        self.board.rows = [0; 6];
        self.board_sync_selected();
    }

    pub(crate) fn clear_filter(&mut self) {
        if self.board.filter.take().is_some() {
            self.board_sync_selected();
        }
    }

    pub(crate) fn open_filter_prompt(&mut self) {
        let current = self
            .board
            .filter
            .as_ref()
            .map(|f| f.text.clone())
            .unwrap_or_default();
        self.overlay = Some(Overlay::Prompt(Prompt {
            title: "Filter".into(),
            label: "words, l:<label> t:<type> @me @none @<actor> ! ? deleted".into(),
            input: LineInput::new(&current),
            purpose: PromptPurpose::Filter,
        }));
    }

    fn board_move(&mut self, dcol: isize, drow: isize) {
        let visible = visible_categories(self.board.show_closed);
        let ci = visible
            .iter()
            .position(|c| cat_index(*c) == self.board.cat)
            .unwrap_or(0);
        let nci = (ci as isize + dcol).clamp(0, visible.len() as isize - 1) as usize;
        self.board.cat = cat_index(visible[nci]);
        let n = column(&self.board, &self.snap, visible[nci]).len();
        let row = self.board.rows[self.board.cat] as isize + drow;
        self.board.rows[self.board.cat] = row.clamp(0, n.saturating_sub(1) as isize) as usize;
        self.board_sync_selected();
    }

    pub(crate) fn board_key(&mut self, k: &KeyEvent) -> bool {
        if keys::left(k) || keys::back_tab(k) {
            self.board_move(-1, 0);
            return true;
        }
        if keys::right(k) || k.code == KeyCode::Tab {
            self.board_move(1, 0);
            return true;
        }
        if keys::up(k) {
            self.board_move(0, -1);
            return true;
        }
        if keys::down(k) {
            self.board_move(0, 1);
            return true;
        }
        match k.code {
            KeyCode::PageUp => {
                self.board_move(0, -5);
                return true;
            }
            KeyCode::PageDown => {
                self.board_move(0, 5);
                return true;
            }
            KeyCode::Enter => {
                if let Some(id) = self.board.selected.clone() {
                    self.open_detail(&id);
                }
                return true;
            }
            _ => {}
        }
        let id = self.board.selected.clone();
        match ch(k) {
            Some('g') => self.board_move(0, -(1 << 20)),
            Some('G') => self.board_move(0, 1 << 20),
            Some('n') => {
                if !self.refuse_read_only() {
                    let status = self.snap.settings.default_status.clone();
                    self.overlay = Some(Overlay::Form(NewForm::new(status)));
                }
            }
            Some('.') => {
                self.board.show_closed = !self.board.show_closed;
                self.board_sync_selected();
            }
            Some('m') => {
                if let Some(id) = id {
                    self.open_move_menu(&id);
                }
            }
            Some('[') => {
                if let Some(id) = id {
                    self.step_status(&id, -1);
                }
            }
            Some(']') => {
                if let Some(id) = id {
                    self.step_status(&id, 1);
                }
            }
            Some('p') => {
                if let Some(id) = id
                    && !self.refuse_read_only()
                {
                    self.overlay = Some(Overlay::Priority { ticket: id });
                }
            }
            Some('C') => {
                if let Some(id) = id {
                    self.claim_or_release(&id);
                }
            }
            Some('D') => {
                if let Some(id) = id {
                    self.confirm_delete(&id);
                }
            }
            _ => return false,
        }
        true
    }

    // ------------------------------------------------- actions shared with the detail screen

    /// The move menu (`m`).
    pub(crate) fn open_move_menu(&mut self, id: &str) {
        if self.refuse_read_only() {
            return;
        }
        let Some(t) = self.snap.ticket(id) else {
            return;
        };
        let seen = t.status.clone();
        let cursor = self
            .snap
            .settings
            .statuses
            .iter()
            .position(|s| s.name == seen)
            .unwrap_or(0);
        self.overlay = Some(Overlay::Move {
            ticket: id.to_string(),
            cursor,
            seen,
        });
    }

    /// Writes a new status, after the human-only and stale checks.
    pub(crate) fn set_status(&mut self, id: &str, status: &str, seen: &str) {
        if self.refuse_human_only(status) {
            return;
        }
        let mut u = TicketUpdate::new(id);
        u.status = Some(status.to_string());
        self.write_guarded(u, "status", &serde_json::Value::String(seen.to_string()));
    }

    /// `[` and `]`: the previous or next status in the project's order.
    pub(crate) fn step_status(&mut self, id: &str, step: isize) {
        if self.refuse_read_only() {
            return;
        }
        let Some(cur) = self.snap.ticket(id).map(|t| t.status.clone()) else {
            return;
        };
        let names = self.status_names();
        let i = names.iter().position(|n| *n == cur);
        let next = match i {
            Some(i) => i as isize + step,
            None => 0,
        };
        if next < 0 || next >= names.len() as isize {
            return self.say(if step < 0 {
                "already the first status"
            } else {
                "already the last status"
            });
        }
        let status = names[next as usize].clone();
        self.set_status(id, &status, &cur);
    }

    /// `C`: claim, release, or take over after a confirmation.
    pub(crate) fn claim_or_release(&mut self, id: &str) {
        if self.refuse_read_only() {
            return;
        }
        let holder = self.snap.ticket(id).and_then(|t| t.holder.clone());
        match holder {
            Some(h) if h == self.snap.me => {
                let id = id.to_string();
                self.write_with(|b| b.release(&id));
            }
            Some(h) => {
                self.overlay = Some(Overlay::Confirm(Confirm {
                    lines: vec![format!("{id} is held by {h}; take the claim over? y/N")],
                    action: ConfirmAction::Takeover(id.to_string()),
                }));
            }
            None => {
                let id = id.to_string();
                self.write_with(|b| b.claim(&id, false));
            }
        }
    }

    /// `D`: delete after a confirmation.
    pub(crate) fn confirm_delete(&mut self, id: &str) {
        if self.refuse_read_only() {
            return;
        }
        let title = self
            .snap
            .ticket(id)
            .map(|t| t.title.clone())
            .unwrap_or_default();
        self.overlay = Some(Overlay::Confirm(Confirm {
            lines: vec![format!(
                "delete {id} \"{}\"? y/N",
                text::truncate(&title, 40)
            )],
            action: ConfirmAction::Delete(id.to_string()),
        }));
    }
}

// ------------------------------------------------------------------ rendering

/// The card's first line: `mt-k3m9x p1 @!?w`.
fn card_head(t: &TicketSummary) -> String {
    let mut s = t.id.clone();
    if let Some(p) = t.priority {
        s.push_str(&format!(" p{p}"));
    }
    let mut m = String::new();
    if t.holder.is_some() {
        m.push('@');
    }
    if t.conflicts > 0 {
        m.push('!');
    }
    if t.asks > 0 {
        m.push('?');
    }
    if t.waiting {
        m.push('w');
    }
    if !m.is_empty() {
        s.push(' ');
        s.push_str(&m);
    }
    s
}

/// Draws the board in `area`: the columns and, on the last line, the selected ticket.
pub(crate) fn render<B: UiBackend>(app: &App<B>, buf: &mut Buffer, area: Rect) {
    if area.height < 2 || area.width < 4 {
        return;
    }
    let b = &app.board;
    let snap = &app.snap;
    let visible = visible_categories(b.show_closed);
    let ci = visible
        .iter()
        .position(|c| cat_index(*c) == b.cat)
        .unwrap_or(0);
    let fit = (usize::from(area.width.saturating_sub(1)) / usize::from(MIN_COL + 1)).max(1);
    let n = visible.len().min(fit);
    let first = ci.saturating_sub(n - 1).min(visible.len() - n);
    let cols = &visible[first..first + n];

    // Column x positions: borders at xs[0..=n].
    let inner = area.width.saturating_sub(n as u16 + 1);
    let base = inner / n as u16;
    let extra = inner % n as u16;
    let mut xs = vec![area.x];
    for i in 0..n as u16 {
        let w = base + u16::from(i < extra);
        xs.push(xs[i as usize] + w + 1);
    }
    let junctions: Vec<u16> = xs[1..n].to_vec();
    let box_h = area.height - 1;
    let top = area.y;
    let bottom = area.y + box_h - 1;
    let w = area.width;

    for &x in &xs {
        draw::vline(buf, x, top + 1, bottom);
    }
    draw::hline(buf, area.x, top, w, "┌", "┐", "┬", &junctions, None);
    if box_h >= 3 {
        draw::hline(buf, area.x, top + 2, w, "├", "┤", "┼", &junctions, None);
    }
    if box_h >= 2 {
        draw::hline(buf, area.x, bottom, w, "└", "┘", "┴", &junctions, None);
    }
    let card_top = top + 3;
    let card_h = bottom.saturating_sub(card_top);
    let per_col = (usize::from(card_h) + 1) / 3;

    for (i, &cat) in cols.iter().enumerate() {
        let x = xs[i] + 1;
        let cw = xs[i + 1] - xs[i] - 1;
        let tickets = column(b, snap, cat);
        let header = format!(" {} {}", cat.as_str().to_uppercase(), tickets.len());
        if box_h >= 3 {
            draw::put(buf, x, top + 1, &header, cw, style::bold());
        }
        let is_cur = cat_index(cat) == b.cat;
        let row = b.rows[cat_index(cat)];
        let scroll = if is_cur && per_col > 0 {
            row.saturating_sub(per_col - 1)
        } else {
            0
        };
        for (k, t) in tickets.iter().skip(scroll).take(per_col).enumerate() {
            let y = card_top + (k as u16) * 3;
            let selected = is_cur && scroll + k == row;
            let mut st = if app.changed.contains_key(&t.id) {
                style::bold()
            } else {
                Style::default()
            };
            if t.deleted {
                st = st.patch(style::dim());
            }
            if selected {
                st = st.patch(style::selected());
                draw::fill(buf, x, y, cw, st);
                if y + 1 < bottom {
                    draw::fill(buf, x, y + 1, cw, st);
                }
                draw::put(buf, x, y, ">", 1, st);
            }
            draw::put(buf, x + 1, y, &card_head(t), cw.saturating_sub(2), st);
            if y + 1 < bottom {
                draw::put(buf, x + 1, y + 1, &t.title, cw.saturating_sub(2), st);
            }
        }
    }

    // The selected ticket, in full, under the board.
    let line_y = area.y + area.height - 1;
    if let Some(t) = b.selected.as_deref().and_then(|id| snap.ticket(id)) {
        let holder = match &t.holder {
            Some(h) => format!("held by {h}"),
            None => "not claimed".into(),
        };
        let line = format!(" {}  {}  ({holder})", t.id, text::clean(&t.title));
        draw::put(buf, area.x, line_y, &line, area.width, Style::default());
    }
}

/// The board's part of the status bar: hidden closed tickets and the filter.
pub(crate) fn status_segment<B: UiBackend>(app: &App<B>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(f) = &app.board.filter {
        out.push(format!("filter: {} (Esc clears)", f.text));
    }
    if !app.board.show_closed {
        let hidden = app
            .snap
            .tickets
            .iter()
            .filter(|t| t.category.is_closed() && on_board(&app.board, &app.snap, t))
            .count();
        if hidden > 0 {
            out.push(format!("{hidden} done hidden (.)"));
        }
    }
    out
}

pub(crate) const HINTS: &str =
    "Enter open  n new  m move  [ ] status  p prio  s sync  i inbox  ? help";
