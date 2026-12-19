//! The event loop: terminal setup and restore, keys, the refresh timer, the editor, the
//! clipboard and the background sync.

use std::io::{self, Stdout, Write};
use std::panic::{self, AssertUnwindSafe, PanicHookInfo};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::cursor::{Hide, Show};
use ratatui::crossterm::event::{self, Event};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};

use crate::app::{App, EditorRequest, Start};
use crate::backend::{UiBackend, UiError};
use crate::model::SyncReport;

/// How long the loop waits for a key before it ticks.
const POLL_MS: u64 = 250;

/// Options of [`run_with`].
#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    /// The screen to open first.
    pub start: Start,
    /// The offset of local time from UTC, in minutes. `None` asks the system (`date +%z`), and
    /// falls back to UTC.
    pub tz_offset_min: Option<i32>,
}

/// Runs the TUI on the board until the human quits. The terminal is restored on every exit,
/// on an error and on a panic.
pub fn run<B: UiBackend>(backend: B) -> io::Result<()> {
    run_with(backend, RunOptions::default())
}

/// Runs the TUI with options.
pub fn run_with<B: UiBackend>(backend: B, options: RunOptions) -> io::Result<()> {
    let tz = options.tz_offset_min.unwrap_or_else(local_offset_minutes);
    let mut app = App::new(backend, now_ms())
        .with_timezone(tz)
        .with_start(options.start);
    let hook = PanicHook::install();
    let result = {
        let mut term = TerminalGuard::enter()?;
        event_loop(&mut app, &mut term)
    };
    drop(hook);
    result
}

enum SyncMsg {
    Step(String),
    Done(Result<SyncReport, UiError>),
}

fn event_loop<B: UiBackend>(app: &mut App<B>, term: &mut TerminalGuard) -> io::Result<()> {
    let (tx, rx) = mpsc::channel::<SyncMsg>();
    loop {
        term.terminal.draw(|f| app.render(f))?;
        if app.should_quit() {
            return Ok(());
        }
        if let Some(req) = app.take_editor_request() {
            let result = term.suspend(|| run_editor(&req));
            app.finish_editor(result);
            continue;
        }
        if let Some(text) = app.take_clipboard() {
            copy_osc52(&text);
        }
        if let Some(job) = app.take_sync_job() {
            let tx = tx.clone();
            thread::spawn(move || {
                let progress = |step: &str| {
                    let _ = tx.send(SyncMsg::Step(step.to_string()));
                };
                let result = panic::catch_unwind(AssertUnwindSafe(|| job.run(&progress)))
                    .unwrap_or_else(|_| Err(UiError::new("E_INTERNAL", "the sync panicked")));
                let _ = tx.send(SyncMsg::Done(result));
            });
        }
        while let Ok(msg) = rx.try_recv() {
            match msg {
                SyncMsg::Step(s) => app.sync_progress(&s),
                SyncMsg::Done(r) => app.sync_finished(r),
            }
        }
        if event::poll(Duration::from_millis(POLL_MS))?
            && let Event::Key(k) = event::read()?
        {
            app.set_now(now_ms());
            app.handle_key(k);
        }
        app.tick(now_ms());
    }
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The local offset from UTC in minutes, from `date +%z`; 0 if that fails.
pub fn local_offset_minutes() -> i32 {
    Command::new("date")
        .arg("+%z")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| parse_offset(s.trim()))
        .unwrap_or(0)
}

/// Parses `+0400`, `-0530`.
fn parse_offset(s: &str) -> Option<i32> {
    let (sign, rest) = match s.as_bytes().first()? {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => return None,
    };
    if rest.len() != 4 || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let h: i32 = rest[..2].parse().ok()?;
    let m: i32 = rest[2..].parse().ok()?;
    Some(sign * (h * 60 + m))
}

struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        if let Err(e) = execute!(io::stdout(), EnterAlternateScreen, Hide) {
            let _ = restore();
            return Err(e);
        }
        match Terminal::new(CrosstermBackend::new(io::stdout())) {
            Ok(terminal) => Ok(TerminalGuard { terminal }),
            Err(e) => {
                let _ = restore();
                Err(e)
            }
        }
    }

    /// Gives the terminal to another program (the editor), then takes it back.
    fn suspend<T>(&mut self, f: impl FnOnce() -> T) -> T {
        let _ = restore();
        let out = f();
        let _ = enable_raw_mode();
        let _ = execute!(io::stdout(), EnterAlternateScreen, Hide);
        let _ = self.terminal.clear();
        out
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = restore();
    }
}

fn restore() -> io::Result<()> {
    disable_raw_mode()?;
    execute!(io::stdout(), LeaveAlternateScreen, Show)?;
    Ok(())
}

type Hook = Box<dyn Fn(&PanicHookInfo<'_>) + Sync + Send + 'static>;

/// A panic hook that restores the terminal before the previous hook prints the panic. Only
/// panics on the UI thread restore it: a panic in the sync thread is caught and reported.
struct PanicHook {
    previous: Arc<Hook>,
}

impl PanicHook {
    fn install() -> Self {
        let previous: Arc<Hook> = Arc::new(panic::take_hook());
        let prev = Arc::clone(&previous);
        let ui = thread::current().id();
        panic::set_hook(Box::new(move |info| {
            if thread::current().id() == ui {
                let _ = restore();
            }
            prev(info);
        }));
        PanicHook { previous }
    }
}

impl Drop for PanicHook {
    fn drop(&mut self) {
        if thread::panicking() {
            return;
        }
        let _ = panic::take_hook();
        let prev = Arc::clone(&self.previous);
        panic::set_hook(Box::new(move |info| prev(info)));
    }
}

static EDIT_SEQ: AtomicU64 = AtomicU64::new(0);

/// Runs `$VISUAL` or `$EDITOR` (else `vi`, or `notepad` on Windows) on a temporary file.
fn run_editor(req: &EditorRequest) -> Result<String, String> {
    let n = EDIT_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "matyan-edit-{}-{}-{n}.{}",
        std::process::id(),
        now_ms(),
        req.extension
    ));
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        f.write_all(req.text.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let editor = std::env::var("VISUAL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("EDITOR")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| if cfg!(windows) { "notepad" } else { "vi" }.to_string());
    let mut parts = editor.split_whitespace();
    let program = parts.next().unwrap_or("vi");
    let status = Command::new(program).args(parts).arg(&path).status();
    let result = match status {
        Ok(s) if s.success() => std::fs::read_to_string(&path).map_err(|e| e.to_string()),
        Ok(s) => Err(format!("{editor} exited with {s}; nothing was saved")),
        Err(e) => Err(format!("{editor}: {e}")),
    };
    let _ = std::fs::remove_file(&path);
    result
}

/// Copies text to the clipboard with OSC 52, which works over SSH.
fn copy_osc52(text: &str) {
    let mut out = io::stdout();
    let _ = write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let _ = out.flush();
}

/// Standard base64 with padding.
pub(crate) fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_encodes() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"mt-9a1cd"), "bXQtOWExY2Q=");
    }

    #[test]
    fn offsets_parse() {
        assert_eq!(parse_offset("+0400"), Some(240));
        assert_eq!(parse_offset("-0530"), Some(-330));
        assert_eq!(parse_offset("UTC"), None);
    }
}
