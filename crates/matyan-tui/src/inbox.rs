//! The inbox (ui.md section 7): asks, conflicts and tickets in review, and the bulk choices of
//! section 6.5.

use std::collections::BTreeMap;

use matyan_core::query::Category;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::App;
use crate::backend::{Resolution, ResolveChoice, TicketUpdate, UiBackend};
use crate::dialogs::{Bulk, Overlay, TextBox, TextPurpose};
use crate::draw::{self, style};
use crate::input::TextArea;
use crate::keys::{self, ch};
use crate::model::{ConflictInfo, ConflictKind, Snapshot};
use crate::review::{PICKABLE, label, row_name, side_word};
use crate::text;

/// The inbox's cursor.
#[derive(Debug, Clone, Default)]
pub(crate) struct InboxState {
    pub cursor: usize,
    /// The item at the cursor, to keep it across refreshes.
    pub key: Option<String>,
}

/// A selectable line of the inbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Item {
    Ask(usize),
    Conflict(usize),
    Review(usize),
}

impl Item {
    fn section(&self) -> usize {
        match self {
            Item::Ask(_) => 0,
            Item::Conflict(_) => 1,
            Item::Review(_) => 2,
        }
    }
}

/// The inbox's conflicts grouped by ticket, in order of first appearance (indexes into
/// `snap.inbox.conflicts`).
pub(crate) fn grouped(snap: &Snapshot) -> Vec<usize> {
    let mut tickets: Vec<&str> = Vec::new();
    for c in &snap.inbox.conflicts {
        if !tickets.contains(&c.ticket.as_str()) {
            tickets.push(&c.ticket);
        }
    }
    let mut out = Vec::new();
    for t in tickets {
        out.extend(
            snap.inbox
                .conflicts
                .iter()
                .enumerate()
                .filter(|(_, c)| c.ticket == t)
                .map(|(i, _)| i),
        );
    }
    out
}

pub(crate) fn items(snap: &Snapshot) -> Vec<Item> {
    let mut out: Vec<Item> = (0..snap.inbox.asks.len()).map(Item::Ask).collect();
    out.extend(grouped(snap).into_iter().map(Item::Conflict));
    out.extend((0..snap.inbox.review.len()).map(Item::Review));
    out
}

fn item_key(snap: &Snapshot, it: Item) -> String {
    match it {
        Item::Ask(i) => snap.inbox.asks[i].id.clone(),
        Item::Conflict(i) => snap.inbox.conflicts[i].id.clone(),
        Item::Review(i) => snap.inbox.review[i].clone(),
    }
}

/// The inbox line of a conflict: `in_progress (ours) vs review (theirs); now review`.
pub(crate) fn conflict_summary(c: &ConflictInfo) -> String {
    let sides = |i: usize| side_word(c, i);
    match c.kind {
        ConflictKind::Field => {
            let parts: Vec<String> = c
                .candidates
                .iter()
                .enumerate()
                .map(|(i, x)| {
                    format!(
                        "{} ({})",
                        x.value.as_ref().map_or("?".into(), text::value),
                        sides(i)
                    )
                })
                .collect();
            let now = c.now.as_ref().map_or("(none)".into(), text::value);
            format!("{}; now {now}", parts.join(" vs "))
        }
        ConflictKind::Desc => "overlapping edits; now merged".into(),
        ConflictKind::Delete => {
            let parts: Vec<String> = c
                .candidates
                .iter()
                .enumerate()
                .map(|(i, x)| {
                    format!(
                        "{} ({})",
                        if x.deletes { "deleted" } else { "edited" },
                        sides(i)
                    )
                })
                .collect();
            let now = if c.deleted_now { "deleted" } else { "restored" };
            format!("{}; now {now}", parts.join(" vs "))
        }
        ConflictKind::Create => {
            let machines: Vec<&str> = c.candidates.iter().map(|x| x.machine.as_str()).collect();
            format!("created on {}; one ticket now", machines.join(" and "))
        }
        ConflictKind::Claim => {
            let who: Vec<&str> = c.candidates.iter().map(|x| x.actor.as_str()).collect();
            format!("claimed at once by {}", who.join(" and "))
        }
        ConflictKind::Cycle => cycle_path(c),
    }
}

/// `mt-a -> mt-b -> mt-a`.
pub(crate) fn cycle_path(c: &ConflictInfo) -> String {
    let mut path: Vec<&str> = c.cycle.iter().map(|(t, _)| t.as_str()).collect();
    if let Some((_, last)) = c.cycle.last() {
        path.push(last);
    }
    if path.is_empty() {
        c.ticket.clone()
    } else {
        path.join(" -> ")
    }
}

impl<B: UiBackend> App<B> {
    pub(crate) fn inbox_after_reload(&mut self) {
        let items = items(&self.snap);
        if let Some(key) = &self.inbox.key
            && let Some(i) = items
                .iter()
                .position(|it| &item_key(&self.snap, *it) == key)
        {
            self.inbox.cursor = i;
        }
        self.inbox.cursor = self.inbox.cursor.min(items.len().saturating_sub(1));
        self.inbox.key = items
            .get(self.inbox.cursor)
            .map(|it| item_key(&self.snap, *it));
    }

    fn inbox_move(&mut self, to: usize) {
        let items = items(&self.snap);
        self.inbox.cursor = to.min(items.len().saturating_sub(1));
        self.inbox.key = items
            .get(self.inbox.cursor)
            .map(|it| item_key(&self.snap, *it));
    }

    fn inbox_item(&self) -> Option<Item> {
        items(&self.snap).get(self.inbox.cursor).copied()
    }

    pub(crate) fn inbox_key(&mut self, k: &KeyEvent) -> bool {
        let items = items(&self.snap);
        let cur = self.inbox.cursor;
        if keys::up(k) {
            self.inbox_move(cur.saturating_sub(1));
            return true;
        }
        if keys::down(k) {
            self.inbox_move(cur + 1);
            return true;
        }
        match k.code {
            KeyCode::PageUp => {
                self.inbox_move(cur.saturating_sub(5));
                return true;
            }
            KeyCode::PageDown => {
                self.inbox_move(cur + 5);
                return true;
            }
            KeyCode::Tab | KeyCode::BackTab => {
                let sec = items.get(cur).map_or(0, Item::section);
                let next = if k.code == KeyCode::Tab {
                    items.iter().position(|it| it.section() > sec)
                } else {
                    items
                        .iter()
                        .position(|it| it.section() + 1 == sec)
                        .or_else(|| items.iter().position(|it| it.section() < sec))
                };
                if let Some(n) = next {
                    self.inbox_move(n);
                }
                return true;
            }
            KeyCode::Enter => {
                match self.inbox_item() {
                    Some(Item::Ask(i)) => {
                        let a = self.snap.inbox.asks[i].clone();
                        self.open_answer(a);
                    }
                    Some(Item::Conflict(i)) => {
                        let c = self.snap.inbox.conflicts[i].clone();
                        self.open_review(&c.ticket, Some(&c.id));
                    }
                    Some(Item::Review(i)) => {
                        let id = self.snap.inbox.review[i].clone();
                        self.open_detail(&id);
                    }
                    None => {}
                }
                return true;
            }
            _ => {}
        }
        match ch(k) {
            Some('g') => self.inbox_move(0),
            Some('G') => self.inbox_move(usize::MAX),
            Some('a') => match self.inbox_item() {
                Some(Item::Review(i)) => {
                    let id = self.snap.inbox.review[i].clone();
                    match self.snap.settings.first_status_in(Category::Done) {
                        Some(done) => {
                            let done = done.to_string();
                            let seen = self
                                .snap
                                .ticket(&id)
                                .map(|t| t.status.clone())
                                .unwrap_or_default();
                            if !self.refuse_read_only() {
                                self.set_status(&id, &done, &seen);
                            }
                        }
                        None => self.say("the project has no done status"),
                    }
                }
                _ => self.say("a approves a ticket in REVIEW"),
            },
            Some('R') => match self.inbox_item() {
                Some(Item::Review(i)) => {
                    let id = self.snap.inbox.review[i].clone();
                    if !self.refuse_read_only() {
                        self.overlay = Some(Overlay::TextBox(TextBox {
                            title: format!(
                                "Return {id} to {}: why?",
                                self.snap.settings.default_status
                            ),
                            area: TextArea::new(""),
                            purpose: TextPurpose::Return(id),
                        }));
                    }
                }
                _ => self.say("R returns a ticket in REVIEW"),
            },
            Some('o') => match self.inbox_item() {
                Some(Item::Ask(i)) => match self.snap.inbox.asks[i].ticket.clone() {
                    Some(t) => self.open_detail(&t),
                    None => self.say("this ask names no ticket"),
                },
                _ => self.say("o opens the ticket an ask names"),
            },
            Some('M') => self.open_bulk(BulkChoice::Keep),
            Some('O') => self.open_bulk(BulkChoice::Ours),
            Some('T') => self.open_bulk(BulkChoice::Theirs),
            _ => return false,
        }
        true
    }

    /// The confirmation of `M`, `O` or `T` (ui.md section 6.5).
    fn open_bulk(&mut self, choice: BulkChoice) {
        if self.refuse_read_only() {
            return;
        }
        let mut per_ticket: BTreeMap<String, Vec<Resolution>> = BTreeMap::new();
        let mut order: Vec<String> = Vec::new();
        let mut skipped = Vec::new();
        let mut count = 0;
        for i in grouped(&self.snap) {
            let c = &self.snap.inbox.conflicts[i];
            match bulk_choice(c, choice) {
                Ok(rc) => {
                    if !order.contains(&c.ticket) {
                        order.push(c.ticket.clone());
                    }
                    per_ticket
                        .entry(c.ticket.clone())
                        .or_default()
                        .push(Resolution {
                            conflict: c.id.clone(),
                            choice: rc,
                        });
                    count += 1;
                }
                Err(why) => skipped.push(format!("{}  {}  {why}", c.id, c.ticket)),
            }
        }
        if count == 0 && skipped.is_empty() {
            return self.say("no conflicts to resolve");
        }
        let updates: Vec<TicketUpdate> = order
            .iter()
            .map(|t| {
                let mut u = TicketUpdate::new(t.clone());
                u.resolutions = per_ticket.remove(t).unwrap_or_default();
                u
            })
            .collect();
        let verb = match choice {
            BulkChoice::Keep => "Keep as they are now",
            BulkChoice::Ours => "Take ours for",
            BulkChoice::Theirs => "Take theirs for",
        };
        let mut lines = vec![format!(
            "{verb}: {} on {}.",
            text::count(count, "conflict", "conflicts"),
            text::count(updates.len(), "ticket", "tickets")
        )];
        lines.push(format!(
            "{} will be written, one per ticket.",
            text::count(updates.len(), "change", "changes")
        ));
        if !skipped.is_empty() {
            lines.push(format!("Skipped ({}):", skipped.len()));
            lines.extend(skipped.into_iter().map(|s| format!("  {s}")));
        }
        self.overlay = Some(Overlay::Bulk(Bulk { lines, updates }));
    }
}

/// The three bulk choices of the inbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BulkChoice {
    Keep,
    Ours,
    Theirs,
}

/// What a bulk choice does to one conflict, or why it doesn't apply.
fn bulk_choice(c: &ConflictInfo, choice: BulkChoice) -> Result<ResolveChoice, String> {
    if c.kind == ConflictKind::Cycle {
        return Err("a cycle is resolved by removing a dependency".into());
    }
    if choice == BulkChoice::Keep {
        return Ok(ResolveChoice::Keep);
    }
    match c.kind {
        ConflictKind::Claim => return Err("a claim can't be taken for someone else".into()),
        ConflictKind::Create => return Err("splitting a collided ID is not in v1".into()),
        _ => {}
    }
    let want_ours = choice == BulkChoice::Ours;
    let picks: Vec<usize> = c
        .candidates
        .iter()
        .enumerate()
        .filter(|(_, x)| x.ours == want_ours)
        .map(|(i, _)| i)
        .collect();
    match picks.as_slice() {
        [i] if *i >= PICKABLE => Err("its candidate is past z: use matyan resolve --pick".into()),
        [i] => Ok(ResolveChoice::Pick(label(*i))),
        [] if want_ours => Err("no candidate from this machine".into()),
        [] => Err("no candidate from elsewhere".into()),
        _ => Err("more than one candidate on that side".into()),
    }
}

// ------------------------------------------------------------------ rendering

/// The lines of the inbox: text from the inner left edge, and the item each belongs to.
fn lines<B: UiBackend>(app: &App<B>, iw: usize) -> Vec<(String, Option<usize>)> {
    let snap = &app.snap;
    let items = items(snap);
    let cur = app.inbox.cursor;
    let mark = |idx: usize| if idx == cur { ">" } else { " " };
    let mut out: Vec<(String, Option<usize>)> = Vec::new();
    let mut idx = 0;
    out.push((format!(" ASKS {}", snap.inbox.asks.len()), None));
    for a in &snap.inbox.asks {
        let ticket = a.ticket.as_deref().unwrap_or("-");
        out.push((
            format!(
                "{}{}  {ticket}  {}  {}",
                mark(idx),
                text::short_ask(&a.id),
                a.actor,
                text::month_day_time(a.hlc.wall_ms, app.tz)
            ),
            Some(idx),
        ));
        for l in text::wrap(&a.question, iw.saturating_sub(4)) {
            out.push((format!("   {l}"), Some(idx)));
        }
        if !a.options.is_empty() {
            let opts: Vec<String> = a
                .options
                .iter()
                .enumerate()
                .map(|(i, o)| format!("{}) {}", i + 1, text::clean(o)))
                .collect();
            out.push((format!("   {}", opts.join("   ")), Some(idx)));
        }
        idx += 1;
    }
    let conflicts: Vec<&ConflictInfo> = items
        .iter()
        .filter_map(|it| match it {
            Item::Conflict(i) => Some(&snap.inbox.conflicts[*i]),
            _ => None,
        })
        .collect();
    out.push((format!(" CONFLICTS {}", conflicts.len()), None));
    let tw = conflicts
        .iter()
        .map(|c| text::width(&c.ticket))
        .max()
        .unwrap_or(8);
    for c in conflicts {
        let name = text::pad(&row_name(c), 11);
        let head = format!(
            " {}{}  {}  {}  ",
            mark(idx),
            c.id,
            text::pad(&c.ticket, tw),
            name
        );
        let indent = text::width(&head);
        let summary = text::wrap(&conflict_summary(c), iw.saturating_sub(indent + 1).max(8));
        for (k, l) in summary.into_iter().enumerate() {
            if k == 0 {
                out.push((format!("{head}{l}"), Some(idx)));
            } else {
                out.push((format!("{}{l}", " ".repeat(indent)), Some(idx)));
            }
        }
        idx += 1;
    }
    out.push((format!(" REVIEW {}", snap.inbox.review.len()), None));
    for id in &snap.inbox.review {
        let (prio, title) = snap
            .ticket(id)
            .map(|t| {
                (
                    t.priority.map_or("  ".into(), |p| format!("p{p}")),
                    text::clean(&t.title),
                )
            })
            .unwrap_or_else(|| ("  ".into(), String::new()));
        out.push((format!(" {}{id}  {prio}  {title}", mark(idx)), Some(idx)));
        idx += 1;
    }
    out
}

pub(crate) fn render<B: UiBackend>(app: &App<B>, buf: &mut Buffer, area: Rect) {
    if area.height < 3 || area.width < 10 {
        return;
    }
    let iw = usize::from(area.width - 2);
    let all = lines(app, iw);
    let h = usize::from(area.height - 2);
    let cur = app.inbox.cursor;
    let first = all.iter().position(|(_, i)| *i == Some(cur)).unwrap_or(0);
    let last = all.iter().rposition(|(_, i)| *i == Some(cur)).unwrap_or(0);
    let start = if last >= h {
        (last + 1 - h).min(first)
    } else {
        0
    };
    draw::boxed(buf, area, None);
    for (k, (l, item)) in all.iter().skip(start).take(h).enumerate() {
        let y = area.y + 1 + k as u16;
        let st = match item {
            Some(i) if *i == cur => style::bold(),
            None => style::title(),
            _ => Style::default(),
        };
        draw::put(buf, area.x + 1, y, l, area.width - 2, st);
    }
}

pub(crate) const HINTS: &str =
    "Enter open  a approve  R return  M keep all  O/T ours/theirs all  b board";
