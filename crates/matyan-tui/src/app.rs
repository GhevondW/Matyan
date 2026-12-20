//! The app: a state machine over screens and boxes, driven by keys and a clock.
//!
//! [`App`] never touches the terminal. The event loop (`crate::terminal`) feeds it keys and
//! ticks, draws it, and carries out what it asks for: open the editor, copy to the clipboard,
//! run a sync on a background thread. Tests drive the same API with synthetic keys.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use matyan_core::query::Category;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use serde_json::Value;

use crate::backend::{SyncJob, TicketUpdate, UiBackend, UiError, WriteReport};
use crate::board::BoardState;
use crate::detail::DetailState;
use crate::dialogs::Overlay;
use crate::inbox::InboxState;
use crate::keys::{self, ch};
use crate::model::{Gate, InvalidData, Snapshot, SyncReport, TrustInfo};
use crate::review::ReviewState;
use crate::text;

/// How long a toast stays (ui.md section 2).
pub const TOAST_MS: u64 = 4_000;
/// How often local data is refreshed (ui.md section 9).
pub const REFRESH_MS: u64 = 2_000;
/// How long a change stays bold (ui.md section 9).
pub const BOLD_MS: u64 = 3_000;
/// The sync box closes by itself after this long when there is nothing new to review.
pub const SYNC_BOX_MS: u64 = 5_000;

/// The screen to open first (`matyan ui [--inbox | --conflicts | --ticket <id>]`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Start {
    #[default]
    Board,
    Inbox,
    Conflicts,
    Ticket(String),
}

/// A request to edit text in `$EDITOR`. The event loop suspends the terminal, runs the editor
/// on a temporary file and calls [`App::finish_editor`] with the result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorRequest {
    pub text: String,
    /// The temporary file's extension, for the editor's syntax mode.
    pub extension: &'static str,
}

/// Which screen is showing, for the event loop and tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenKind {
    Board,
    Detail,
    Inbox,
    Review,
    Trust,
    Invalid,
    Broken,
}

/// Whether the project could be opened.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Mode {
    Open,
    Trust(TrustInfo),
    Invalid(InvalidData),
    /// The backend failed to open the project at all.
    Broken(String),
}

/// A screen above the board.
#[derive(Debug, Clone)]
pub(crate) enum Screen {
    Detail(DetailState),
    Inbox,
    Review(ReviewState),
}

/// What the editor was opened for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EditPurpose {
    /// `e` on a ticket: the description, with the head shown when editing began.
    Description {
        ticket: String,
        base: Option<String>,
        original: String,
    },
    /// `E` on a ticket: the whole ticket in the view format.
    View { ticket: String, original: String },
    /// `Ctrl-E` in a multi-line box: the text goes back into the box.
    TextBox,
    /// `Ctrl-E` in the new-ticket form: the description.
    FormDescription,
    /// `e` on a description conflict.
    ConflictText { ticket: String, conflict: String },
}

/// The sync running in the background, if any.
#[derive(Debug, Clone, Default)]
pub(crate) struct SyncState {
    pub running: bool,
    pub step: String,
}

#[derive(Debug, Clone)]
pub(crate) struct Toast {
    pub text: String,
    pub until: u64,
}

/// The app state. See the module documentation.
pub struct App<B: UiBackend> {
    pub(crate) backend: B,
    pub(crate) now_ms: u64,
    pub(crate) tz: i32,
    pub(crate) mode: Mode,
    pub(crate) read_only: bool,
    pub(crate) loaded: bool,
    pub(crate) snap: Snapshot,
    pub(crate) board: BoardState,
    pub(crate) inbox: InboxState,
    pub(crate) stack: Vec<Screen>,
    pub(crate) overlay: Option<Overlay>,
    /// A sync result waiting for the box in front of it to close.
    pub(crate) queued_sync_box: Option<Overlay>,
    /// An edit (a text box, the new-ticket form) behind the write-lock box: it comes back when
    /// that box closes, so what was typed is not lost.
    pub(crate) resume_box: Option<Overlay>,
    pub(crate) toast: Option<Toast>,
    pub(crate) toasts: VecDeque<String>,
    pub(crate) sync: SyncState,
    pub(crate) last_refresh_ms: u64,
    /// The error the last timed refresh showed, so that it is not repeated every two seconds.
    pub(crate) refresh_error: Option<String>,
    /// Tickets shown in bold until the given time.
    pub(crate) changed: HashMap<String, u64>,
    pub(crate) editor: Option<EditorRequest>,
    pub(crate) editing: Option<EditPurpose>,
    pub(crate) clipboard: Option<String>,
    pub(crate) sync_job: Option<SyncJob>,
    pub(crate) quit: bool,
    pub(crate) start: Start,
}

impl<B: UiBackend> App<B> {
    /// Opens the project through the backend. Nothing is drawn yet.
    pub fn new(backend: B, now_ms: u64) -> Self {
        let mut app = App {
            backend,
            now_ms,
            tz: 0,
            mode: Mode::Open,
            read_only: false,
            loaded: false,
            snap: Snapshot::default(),
            board: BoardState::default(),
            inbox: InboxState::default(),
            stack: Vec::new(),
            overlay: None,
            queued_sync_box: None,
            resume_box: None,
            toast: None,
            toasts: VecDeque::new(),
            sync: SyncState::default(),
            last_refresh_ms: now_ms,
            refresh_error: None,
            changed: HashMap::new(),
            editor: None,
            editing: None,
            clipboard: None,
            sync_job: None,
            quit: false,
            start: Start::Board,
        };
        app.open_gate();
        app
    }

    /// Shows local times with this offset from UTC, in minutes.
    pub fn with_timezone(mut self, offset_min: i32) -> Self {
        self.tz = offset_min;
        self
    }

    /// Opens this screen first (after the trust screen, if the project is not trusted).
    pub fn with_start(mut self, start: Start) -> Self {
        self.start = start;
        if self.mode == Mode::Open {
            self.go_start();
        }
        self
    }

    /// Handles one key.
    pub fn handle_key(&mut self, key: KeyEvent) {
        if !keys::is_press(&key) {
            return;
        }
        // A toast stays until the next key (ui.md section 2).
        self.toast = None;
        match self.mode.clone() {
            Mode::Trust(_) => return self.trust_key(&key),
            Mode::Invalid(_) | Mode::Broken(_) => return self.invalid_key(&key),
            Mode::Open => {}
        }
        // `Ctrl-C` quits at once, from a box too; staged conflict choices still ask first
        // (ui.md section 3).
        if keys::ctrl(&key, 'c') {
            return self.navigate(Nav::Quit);
        }
        if self.overlay.is_some() {
            self.overlay_key(&key);
            if self.overlay.is_none() {
                self.overlay = self.resume_box.take();
            }
            self.show_queued_sync_box();
            return;
        }
        if self.screen_key(&key) {
            return;
        }
        self.global_key(&key);
    }

    /// Handles pasted text (bracketed paste): it goes into the open text input as text, never
    /// as keys, so a line break in it doesn't save a prompt and the rest doesn't run as
    /// commands. Outside an input a paste does nothing.
    pub fn handle_paste(&mut self, pasted: &str) {
        if self.mode != Mode::Open {
            return;
        }
        match &mut self.overlay {
            Some(Overlay::Prompt(p)) => p.input.insert_str(pasted),
            Some(Overlay::TextBox(t)) => t.area.insert_str(pasted),
            Some(Overlay::Form(f)) => match f.focus {
                0 => f.title.insert_str(pasted),
                1 => f.ticket_type.insert_str(pasted),
                3 => f.labels.insert_str(pasted),
                _ => {}
            },
            _ => {}
        }
    }

    /// Advances the clock: toasts expire, local data is refreshed every two seconds, the sync
    /// box closes by itself.
    pub fn tick(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
        if self.toast.as_ref().is_some_and(|t| now_ms >= t.until) {
            self.toast = None;
        }
        if self.toast.is_none()
            && let Some(next) = self.toasts.pop_front()
        {
            self.toast = Some(Toast {
                text: next,
                until: now_ms + TOAST_MS,
            });
        }
        self.changed.retain(|_, until| *until > now_ms);
        if let Some(Overlay::Sync(b)) = &self.overlay
            && b.auto_close
            && now_ms >= b.opened_ms + SYNC_BOX_MS
        {
            self.overlay = None;
            self.show_queued_sync_box();
        }
        if self.mode == Mode::Open && now_ms >= self.last_refresh_ms + REFRESH_MS {
            self.refresh_now(false);
        }
    }

    /// Sets the clock without doing anything else.
    pub fn set_now(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
    }

    /// Draws the app.
    pub fn render(&self, frame: &mut Frame<'_>) {
        crate::frame::render(self, frame);
    }

    /// The editor request, once: the event loop runs the editor.
    pub fn take_editor_request(&mut self) -> Option<EditorRequest> {
        self.editor.take()
    }

    /// The editor's result: the edited text, or an error message.
    pub fn finish_editor(&mut self, result: Result<String, String>) {
        let Some(purpose) = self.editing.take() else {
            return;
        };
        match result {
            Ok(text) => self.editor_done(purpose, text),
            Err(e) => self.say(format!("the editor failed: {e}")),
        }
    }

    /// Text to copy to the clipboard (OSC 52), once.
    pub fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }

    /// The sync to run in the background, once.
    pub fn take_sync_job(&mut self) -> Option<SyncJob> {
        self.sync_job.take()
    }

    /// A step of the running sync, for the status bar.
    pub fn sync_progress(&mut self, step: &str) {
        self.sync.step = step.to_string();
    }

    /// The sync ended: show the result box and refresh.
    pub fn sync_finished(&mut self, result: Result<SyncReport, UiError>) {
        self.sync = SyncState::default();
        self.reload(false);
        let auto_close = match &result {
            Ok(r) => r.new_conflicts.is_empty() && !r.status.is_failure(),
            Err(_) => false,
        };
        let b = Overlay::Sync(crate::dialogs::SyncBox {
            result,
            opened_ms: self.now_ms,
            auto_close,
        });
        if self.overlay.is_none() {
            self.overlay = Some(b);
        } else {
            self.queued_sync_box = Some(b);
        }
    }

    /// Whether the app wants to quit.
    pub fn should_quit(&self) -> bool {
        self.quit
    }

    /// Whether a sync is running.
    pub fn sync_running(&self) -> bool {
        self.sync.running
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    /// The screen showing.
    pub fn screen(&self) -> ScreenKind {
        match &self.mode {
            Mode::Trust(_) => return ScreenKind::Trust,
            Mode::Invalid(_) => return ScreenKind::Invalid,
            Mode::Broken(_) => return ScreenKind::Broken,
            Mode::Open => {}
        }
        match self.stack.last() {
            None => ScreenKind::Board,
            Some(Screen::Detail(_)) => ScreenKind::Detail,
            Some(Screen::Inbox) => ScreenKind::Inbox,
            Some(Screen::Review(_)) => ScreenKind::Review,
        }
    }

    /// The name of the open box, if any (for tests).
    pub fn overlay_name(&self) -> Option<&'static str> {
        self.overlay.as_ref().map(Overlay::name)
    }

    /// The toast showing, if any.
    pub fn toast_text(&self) -> Option<&str> {
        self.toast.as_ref().map(|t| t.text.as_str())
    }

    /// Every toast waiting, the one showing first (for tests).
    pub fn toasts(&self) -> Vec<String> {
        self.toast
            .iter()
            .map(|t| t.text.clone())
            .chain(self.toasts.iter().cloned())
            .collect()
    }

    /// The ticket selected on the board.
    pub fn selected_ticket(&self) -> Option<&str> {
        self.board.selected.as_deref()
    }

    /// The ticket of the detail screen or conflict review showing, if any.
    pub fn current_ticket(&self) -> Option<&str> {
        match self.stack.last()? {
            Screen::Detail(d) => Some(&d.id),
            Screen::Review(r) => Some(&r.ticket),
            Screen::Inbox => None,
        }
    }

    // ------------------------------------------------------------------ opening

    pub(crate) fn open_gate(&mut self) {
        match self.backend.gate() {
            Ok(Gate::Open) => {
                self.mode = Mode::Open;
                self.reload(false);
            }
            Ok(Gate::Untrusted(info)) => self.mode = Mode::Trust(info),
            Ok(Gate::Invalid(data)) => self.mode = Mode::Invalid(data),
            Err(e) => self.mode = Mode::Broken(e.to_string()),
        }
    }

    fn go_start(&mut self) {
        match self.start.clone() {
            Start::Board => {}
            Start::Inbox => self.stack = vec![Screen::Inbox],
            Start::Conflicts => {
                if !self.open_first_review() {
                    self.stack = vec![Screen::Inbox];
                }
            }
            Start::Ticket(id) => self.open_detail(&id),
        }
    }

    fn trust_key(&mut self, k: &KeyEvent) {
        match ch(k) {
            Some('y') => match self.backend.trust() {
                Ok(()) => {
                    self.open_gate();
                    if self.mode == Mode::Open {
                        self.go_start();
                    }
                }
                Err(e) => self.say(e.to_string()),
            },
            Some('r') => {
                self.read_only = true;
                self.mode = Mode::Open;
                self.reload(false);
                self.go_start();
            }
            Some('q') => self.quit = true,
            _ if keys::ctrl(k, 'c') || k.code == KeyCode::Esc => self.quit = true,
            _ => {}
        }
    }

    fn invalid_key(&mut self, k: &KeyEvent) {
        match ch(k) {
            Some('r') => {
                self.open_gate();
                if self.mode == Mode::Open {
                    self.go_start();
                }
            }
            Some('q') => self.quit = true,
            _ if keys::ctrl(k, 'c') || k.code == KeyCode::Esc => self.quit = true,
            _ => {}
        }
    }

    // ------------------------------------------------------------------ keys

    fn screen_key(&mut self, k: &KeyEvent) -> bool {
        match self.stack.last() {
            None => self.board_key(k),
            Some(Screen::Detail(_)) => self.detail_key(k),
            Some(Screen::Inbox) => self.inbox_key(k),
            Some(Screen::Review(_)) => self.review_key(k),
        }
    }

    fn global_key(&mut self, k: &KeyEvent) {
        if k.code == KeyCode::Esc {
            return self.navigate(Nav::Back);
        }
        match ch(k) {
            Some('b') => self.navigate(Nav::Board),
            Some('i') => self.navigate(Nav::Inbox),
            Some('!') => self.navigate(Nav::FirstReview),
            Some('/') => {
                self.navigate(Nav::Board);
                if self.stack.is_empty() {
                    self.open_filter_prompt();
                }
            }
            Some('s') => self.start_sync(),
            Some('r') => {
                self.refresh_now(true);
                self.say("refreshed");
            }
            Some('P') => self.open_projects(),
            Some('?') => self.overlay = Some(Overlay::Help),
            Some('q') => {
                if self.stack.is_empty() {
                    self.navigate(Nav::Quit);
                } else {
                    self.navigate(Nav::Back);
                }
            }
            _ => {}
        }
    }

    /// The choices staged in the conflict review showing, if it is showing.
    pub(crate) fn staged_choices(&self) -> usize {
        match self.stack.last() {
            Some(Screen::Review(r)) => r.staged_count(),
            _ => 0,
        }
    }

    /// Asks `discard N staged choices? y/N` before `action`, if the conflict review has staged
    /// choices. Returns whether it asked.
    pub(crate) fn ask_discard(&mut self, action: crate::dialogs::ConfirmAction) -> bool {
        let staged = self.staged_choices();
        if staged == 0 {
            return false;
        }
        self.overlay = Some(Overlay::Confirm(crate::dialogs::Confirm {
            lines: vec![format!(
                "discard {}? y/N",
                text::count(staged, "staged choice", "staged choices")
            )],
            action,
        }));
        true
    }

    /// Moves between screens, asking first when the conflict review has staged choices.
    pub(crate) fn navigate(&mut self, nav: Nav) {
        if !self.ask_discard(crate::dialogs::ConfirmAction::Discard(nav)) {
            self.navigate_now(nav);
        }
    }

    pub(crate) fn navigate_now(&mut self, nav: Nav) {
        match nav {
            Nav::Back => {
                if self.stack.pop().is_none() {
                    // Esc on the board clears the filter.
                    self.clear_filter();
                }
            }
            Nav::Board => self.stack.clear(),
            Nav::Inbox => {
                if !matches!(self.stack.last(), Some(Screen::Inbox)) {
                    self.stack = vec![Screen::Inbox];
                }
            }
            Nav::FirstReview => {
                if !self.open_first_review() {
                    self.say("no unresolved conflicts");
                }
            }
            Nav::Review(step) => self.review_step(step),
            Nav::Quit => self.quit = true,
        }
    }

    // ------------------------------------------------------------------ sync

    pub(crate) fn start_sync(&mut self) {
        if self.sync.running {
            let step = if self.sync.step.is_empty() {
                "starting"
            } else {
                &self.sync.step
            };
            return self.say(format!("sync running: {step}"));
        }
        match self.backend.sync_job() {
            Ok(job) => {
                self.sync = SyncState {
                    running: true,
                    step: "commit".into(),
                };
                self.sync_job = Some(job);
            }
            Err(e) => self.show_error(e),
        }
    }

    // ------------------------------------------------------------------ refresh

    /// Refreshes local data now (`r`, the timer, after a sync).
    pub(crate) fn refresh_now(&mut self, force: bool) {
        self.last_refresh_ms = self.now_ms;
        match self.backend.refresh() {
            Ok(changed) => {
                self.refresh_error = None;
                if changed || force {
                    self.reload(false);
                }
            }
            // The timer tries again in two seconds: a busy write lock (a sync, another process)
            // is not worth a box, and an error that stays is shown once, not every two seconds.
            Err(e) if !force && e.is_locked() => {}
            Err(e) => {
                let text = e.to_string();
                if force || self.refresh_error.as_deref() != Some(text.as_str()) {
                    self.refresh_error = Some(text);
                    self.show_error(e);
                }
            }
        }
    }

    /// Reads a new snapshot and updates every screen. `own` is true after this app's own write:
    /// the selection then follows the ticket, and nothing is announced.
    pub(crate) fn reload(&mut self, own: bool) {
        let new = match self.backend.snapshot() {
            Ok(s) => s,
            // A toast, never the lock box: after a write that succeeded, `Nothing was written.
            // Try again.` would be false and a retry would write twice. The next refresh sees
            // the index moved and reads again.
            Err(e) => return self.say(e.to_string()),
        };
        let old = std::mem::replace(&mut self.snap, new);
        let first = !self.loaded;
        self.loaded = true;
        if !first {
            self.mark_changed(&old);
            if !own {
                self.announce(&old);
            }
        }
        self.board_after_reload(&old, own || first);
        self.inbox_after_reload();
        self.screens_after_reload(own);
    }

    fn mark_changed(&mut self, old: &Snapshot) {
        let before: HashMap<&str, _> = old
            .tickets
            .iter()
            .map(|t| (t.id.as_str(), t.updated))
            .collect();
        for t in &self.snap.tickets {
            if before.get(t.id.as_str()) != Some(&t.updated) {
                self.changed.insert(t.id.clone(), self.now_ms + BOLD_MS);
            }
        }
    }

    /// New asks, new conflicts, claims taken or lost: one toast each (ui.md section 9).
    fn announce(&mut self, old: &Snapshot) {
        let me = self.snap.me.clone();
        let old_asks: HashSet<&str> = old.inbox.asks.iter().map(|a| a.id.as_str()).collect();
        let mut out = Vec::new();
        for a in &self.snap.inbox.asks {
            if !old_asks.contains(a.id.as_str()) {
                let on = a
                    .ticket
                    .as_deref()
                    .map(|t| format!(" on {t}"))
                    .unwrap_or_default();
                out.push(format!(
                    "new ask {}{on}: {}",
                    text::short_ask(&a.id),
                    text::clean(&a.question)
                ));
            }
        }
        let old_cf: HashSet<&str> = old.inbox.conflicts.iter().map(|c| c.id.as_str()).collect();
        for c in &self.snap.inbox.conflicts {
            if !old_cf.contains(c.id.as_str()) {
                out.push(format!(
                    "new conflict {} on {} ({})",
                    c.id,
                    c.ticket,
                    crate::review::row_name(c)
                ));
            }
        }
        let old_holders: HashMap<&str, Option<&str>> = old
            .tickets
            .iter()
            .map(|t| (t.id.as_str(), t.holder.as_deref()))
            .collect();
        for t in &self.snap.tickets {
            let before = old_holders.get(t.id.as_str()).copied().flatten();
            let now = t.holder.as_deref();
            if before == now {
                continue;
            }
            if let Some(h) = now
                && h != me
            {
                out.push(format!("{} claimed by {h}", t.id));
            }
            if before == Some(me.as_str()) && now != Some(me.as_str()) {
                out.push(format!("your claim on {} ended", t.id));
            }
        }
        for m in out {
            self.say(m);
        }
    }

    fn screens_after_reload(&mut self, own: bool) {
        let me = self.snap.me.clone();
        let mut gone = Vec::new();
        let mut errors = Vec::new();
        for (i, screen) in self.stack.iter_mut().enumerate() {
            let read = match screen {
                Screen::Detail(d) => self
                    .backend
                    .ticket(&d.id)
                    .map(|new| d.update(new, &me, own)),
                Screen::Review(r) => self.backend.ticket(&r.ticket).map(|new| {
                    let notes = r.update(new, own);
                    self.toasts.extend(notes);
                }),
                Screen::Inbox => Ok(()),
            };
            match read {
                Ok(()) => {}
                // Only a ticket that no longer exists closes its screen. Any other error (a
                // busy write lock in the read's own refresh, ...) keeps the screen as it was,
                // staged conflict choices included.
                Err(e) if e.code == "E_NOT_FOUND" => gone.push(i),
                Err(e) => errors.push(e.to_string()),
            }
        }
        errors.dedup();
        for e in errors {
            self.say(e);
        }
        if let Some(&first) = gone.first() {
            self.stack.truncate(first);
            self.say("the ticket is gone");
        }
    }

    // ------------------------------------------------------------------ writes

    /// Refuses a write in read-only mode, with a toast.
    pub(crate) fn refuse_read_only(&mut self) -> bool {
        if self.read_only {
            self.say("read-only: this project is not trusted on this machine");
        }
        self.read_only
    }

    /// Refuses a human-only status in agent mode, with a toast.
    pub(crate) fn refuse_human_only(&mut self, status: &str) -> bool {
        let refused = self.snap.status.agent_mode && self.snap.settings.is_human_only(status);
        if refused {
            self.say(format!(
                "only a human may set {status}: this TUI runs in agent mode"
            ));
        }
        refused
    }

    /// The unresolved conflict IDs of a ticket.
    fn open_conflicts(&mut self, id: &str) -> BTreeSet<String> {
        self.backend
            .ticket(id)
            .map(|d| d.conflicts.into_iter().map(|c| c.id).collect())
            .unwrap_or_default()
    }

    /// Writes an update and reports it. Returns whether it was written.
    pub(crate) fn write_update(&mut self, update: TicketUpdate) -> bool {
        if self.refuse_read_only() {
            return false;
        }
        let id = update.id.clone();
        let explicit: BTreeSet<String> = update
            .resolutions
            .iter()
            .map(|r| r.conflict.clone())
            .collect();
        let before = self.open_conflicts(&id);
        match self.backend.update(update) {
            Ok(report) => {
                self.after_write(&report);
                let after = self.open_conflicts(&id);
                for cf in before.difference(&after) {
                    if !explicit.contains(cf) {
                        self.say(format!("this also resolved {cf}"));
                    }
                }
                true
            }
            Err(e) => {
                self.show_error(e);
                false
            }
        }
    }

    /// Runs another kind of write (claim, answer, create, ...) and reports it.
    pub(crate) fn write_with(
        &mut self,
        f: impl FnOnce(&mut B) -> Result<WriteReport, UiError>,
    ) -> Option<WriteReport> {
        if self.refuse_read_only() {
            return None;
        }
        match f(&mut self.backend) {
            Ok(report) => {
                self.after_write(&report);
                Some(report)
            }
            Err(e) => {
                self.show_error(e);
                None
            }
        }
    }

    fn after_write(&mut self, report: &WriteReport) {
        self.reload(true);
        if report.lines.is_empty() {
            self.say(if report.change.is_some() {
                "saved"
            } else {
                "nothing to write"
            });
        } else {
            self.say(report.lines.join("; "));
        }
        for s in &report.skipped {
            self.say(s.clone());
        }
    }

    /// Shows a backend error: a box for a busy write lock (ui.md section 9), a toast otherwise.
    /// An edit in progress is never lost: a text box or the form waits behind the lock box and
    /// comes back when it closes; any other open box stays, and the error is a toast.
    pub(crate) fn show_error(&mut self, e: UiError) {
        if !e.is_locked() {
            return self.say(e.to_string());
        }
        match self.overlay.take() {
            None => {}
            Some(edit @ (Overlay::TextBox(_) | Overlay::Form(_))) => self.resume_box = Some(edit),
            Some(other) => {
                self.overlay = Some(other);
                return self.say(e.to_string());
            }
        }
        self.overlay = Some(Overlay::Message(crate::dialogs::Message {
            title: "The write lock is busy".into(),
            lines: vec![e.message, "Nothing was written. Try again.".into()],
        }));
    }

    /// Queues a toast.
    pub(crate) fn say(&mut self, msg: impl Into<String>) {
        let text = msg.into();
        if self.toast.is_none() {
            self.toast = Some(Toast {
                text,
                until: self.now_ms + TOAST_MS,
            });
        } else {
            self.toasts.push_back(text);
        }
    }

    /// Asks the event loop to open the editor.
    pub(crate) fn open_editor(&mut self, text: String, extension: &'static str, p: EditPurpose) {
        self.editor = Some(EditorRequest { text, extension });
        self.editing = Some(p);
    }

    fn editor_done(&mut self, purpose: EditPurpose, edited: String) {
        match purpose {
            EditPurpose::Description {
                ticket,
                base,
                original,
            } => {
                if edited == original {
                    return self.say("description unchanged");
                }
                let mut u = TicketUpdate::new(ticket);
                u.description = Some(crate::backend::DescriptionEdit { base, text: edited });
                self.write_update(u);
            }
            EditPurpose::View { ticket, original } => {
                if edited == original {
                    return self.say("unchanged");
                }
                self.write_with(|b| b.apply_view_text(&ticket, &original, &edited));
            }
            EditPurpose::TextBox => {
                if let Some(Overlay::TextBox(t)) = &mut self.overlay {
                    t.area = crate::input::TextArea::new(edited.trim_end_matches('\n'));
                }
            }
            EditPurpose::FormDescription => {
                if let Some(Overlay::Form(f)) = &mut self.overlay {
                    f.description = (!edited.trim().is_empty()).then_some(edited);
                }
            }
            EditPurpose::ConflictText { ticket, conflict } => {
                self.review_text_edited(&ticket, &conflict, edited);
            }
        }
    }

    fn show_queued_sync_box(&mut self) {
        if self.overlay.is_none()
            && let Some(mut b) = self.queued_sync_box.take()
        {
            // Its five seconds start when it shows, not when the sync ended.
            if let Overlay::Sync(s) = &mut b {
                s.opened_ms = self.now_ms;
            }
            self.overlay = Some(b);
        }
    }

    // ------------------------------------------------------------------ helpers

    /// The status names of the project, in order.
    pub(crate) fn status_names(&self) -> Vec<String> {
        self.snap
            .settings
            .statuses
            .iter()
            .map(|s| s.name.clone())
            .collect()
    }

    /// The tickets of the conflict review, in inbox order (ui.md sections 6.1 and 7): tickets
    /// of the inbox's conflicts first, grouped, then tickets with only claim conflicts.
    pub(crate) fn review_tickets(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for c in &self.snap.inbox.conflicts {
            if !out.contains(&c.ticket) {
                out.push(c.ticket.clone());
            }
        }
        for t in &self.snap.tickets {
            if t.conflicts > 0 && !out.contains(&t.id) {
                out.push(t.id.clone());
            }
        }
        out
    }

    /// Opens the detail screen of a ticket.
    pub(crate) fn open_detail(&mut self, id: &str) {
        match self.backend.ticket(id) {
            Ok(d) => self.stack.push(Screen::Detail(DetailState::new(d))),
            Err(e) => self.show_error(e),
        }
    }

    /// Opens the conflict review of the first ticket with conflicts. Returns false if none.
    pub(crate) fn open_first_review(&mut self) -> bool {
        match self.review_tickets().first().cloned() {
            Some(t) => {
                self.open_review(&t, None);
                true
            }
            None => false,
        }
    }

    /// Opens the conflict review of a ticket, with a conflict selected.
    pub(crate) fn open_review(&mut self, ticket: &str, conflict: Option<&str>) {
        match self.backend.ticket(ticket) {
            Ok(d) => {
                let r = ReviewState::new(d, conflict);
                if let Some(Screen::Review(cur)) = self.stack.last_mut() {
                    *cur = r;
                } else {
                    self.stack.push(Screen::Review(r));
                }
            }
            Err(e) => self.show_error(e),
        }
    }

    /// Opens the list of known projects (`P`).
    fn open_projects(&mut self) {
        match self.backend.projects() {
            Ok(list) if list.is_empty() => self.say("no other projects known on this machine"),
            Ok(list) => {
                let cursor = list.iter().position(|p| p.current).unwrap_or(0);
                self.overlay = Some(Overlay::Projects { list, cursor });
            }
            Err(e) => self.show_error(e),
        }
    }

    /// Switches to another project and opens it as at start.
    pub(crate) fn switch_project(&mut self, manifest: &str) {
        match self.backend.switch_project(manifest) {
            Ok(()) => {
                self.stack.clear();
                self.board = BoardState::default();
                self.inbox = InboxState::default();
                self.read_only = false;
                self.loaded = false;
                self.refresh_error = None;
                self.open_gate();
            }
            Err(e) => self.show_error(e),
        }
    }

    /// The value of a field of a ticket now, read again from the backend (for the stale-write
    /// check of ui.md section 5), with its writer.
    pub(crate) fn field_now(&mut self, id: &str, field: &str) -> Option<(Value, String)> {
        let d = self.backend.ticket(id).ok()?;
        let f = d.fields.get(field)?;
        Some((f.value.clone(), f.actor.clone()))
    }

    /// Writes `update` unless `field` changed since the human saw `seen`; then asks first
    /// (ui.md section 5, editing rules).
    pub(crate) fn write_guarded(&mut self, update: TicketUpdate, field: &str, seen: &Value) {
        if self.refuse_read_only() {
            return;
        }
        if let Some((now, actor)) = self.field_now(&update.id, field)
            && &now != seen
            && actor != self.snap.me
        {
            let mine = crate::detail::new_value_of(&update, field).unwrap_or(Value::Null);
            self.overlay = Some(Overlay::Confirm(crate::dialogs::Confirm {
                lines: vec![format!(
                    "{field} changed to {} by {actor} while you were editing; write {} anyway? y/N",
                    text::value(&now),
                    text::value(&mine)
                )],
                action: crate::dialogs::ConfirmAction::Write(Box::new(update)),
            }));
            return;
        }
        self.write_update(update);
    }

    /// The board's category counts, for tests.
    pub fn category_counts(&self) -> BTreeMap<Category, usize> {
        let mut out = BTreeMap::new();
        for t in self.snap.tickets.iter().filter(|t| !t.deleted) {
            *out.entry(t.category).or_insert(0) += 1;
        }
        out
    }
}

/// Where to go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Nav {
    Back,
    Board,
    Inbox,
    FirstReview,
    /// The next (`1`) or previous (`-1`) ticket of the conflict review.
    Review(isize),
    Quit,
}
