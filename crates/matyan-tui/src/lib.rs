//! Matyan's terminal UI, `matyan ui` (ADR-0013, `docs/spec/ui.md`): the board by status
//! category, the ticket detail, the inbox, the conflict review (requirement R1) and the sync
//! key, with the status bar that always shows the sync state.
//!
//! The UI is written against [`UiBackend`], the engine operations it needs; the engine adapter
//! implements it, and [`fake::FakeBackend`] implements it in memory for tests. [`App`] is the
//! state machine (keys in, a frame out, no terminal); [`run`] is the event loop on a real
//! terminal.

pub mod backend;
pub mod engine;
pub mod fake;
pub mod model;

mod app;
mod board;
mod detail;
mod dialogs;
mod diff3;
mod draw;
mod frame;
mod inbox;
mod input;
mod keys;
mod review;
mod terminal;
mod text;

pub use app::{App, EditorRequest, ScreenKind, Start};
pub use backend::{
    DescriptionEdit, NewTicket, Resolution, ResolveChoice, SyncJob, SyncProgress, TicketUpdate,
    UiBackend, UiError, WriteReport,
};
pub use engine::{EngineBackend, OptionsFn, tui_options};
pub use terminal::{RunOptions, local_offset_minutes, now_ms, run, run_with};

/// Draws the app on an in-memory terminal of `width` × `height` and returns its rows as the
/// ASCII of the ui.md mockups: box lines as `+`, `-` and `|`, `…` as `~`, trailing spaces cut.
pub fn render_ascii<B: UiBackend>(app: &App<B>, width: u16, height: u16) -> Vec<String> {
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height))
        .expect("the test backend never fails");
    terminal
        .draw(|f| app.render(f))
        .expect("the test backend never fails");
    draw::ascii_lines(terminal.backend().buffer())
}

/// Draws the app on an in-memory terminal and returns the buffer, styles included.
pub fn render_buffer<B: UiBackend>(
    app: &App<B>,
    width: u16,
    height: u16,
) -> ratatui::buffer::Buffer {
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height))
        .expect("the test backend never fails");
    terminal
        .draw(|f| app.render(f))
        .expect("the test backend never fails");
    terminal.backend().buffer().clone()
}
