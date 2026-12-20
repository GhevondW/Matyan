//! The event loop: terminal setup and restore, keys, the refresh timer, the editor, the
//! clipboard and the background sync.

use std::io::{self, Stdout, Write};
use std::panic::{self, AssertUnwindSafe, PanicHookInfo};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::cursor::{Hide, Show};
use ratatui::crossterm::event::{self, DisableBracketedPaste, EnableBracketedPaste, Event};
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
        if event::poll(Duration::from_millis(POLL_MS))? {
            match event::read()? {
                Event::Key(k) => {
                    app.set_now(now_ms());
                    app.handle_key(k);
                }
                Event::Paste(text) => {
                    app.set_now(now_ms());
                    app.handle_paste(&text);
                }
                _ => {}
            }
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
        ACTIVE.store(true, Ordering::SeqCst);
        if let Err(e) = execute!(io::stdout(), EnterAlternateScreen, Hide) {
            let _ = restore();
            return Err(e);
        }
        enable_paste();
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
        ACTIVE.store(true, Ordering::SeqCst);
        let _ = execute!(io::stdout(), EnterAlternateScreen, Hide);
        enable_paste();
        let _ = self.terminal.clear();
        out
    }
}

/// Bracketed paste: the terminal hands a paste over as one `Event::Paste`, so its line breaks
/// are not `Enter` keys and its letters are not commands. A terminal without it (the legacy
/// Windows console) still works, with pastes as keys.
fn enable_paste() {
    let _ = execute!(io::stdout(), EnableBracketedPaste);
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = restore();
    }
}

/// Whether the terminal is in the TUI's modes. A panic restores the terminal twice, in the hook
/// and in the guard's drop: the second must do nothing, because leaving the alternate screen
/// again restores the cursor again, and the shell's prompt would then overwrite the panic
/// message.
static ACTIVE: AtomicBool = AtomicBool::new(false);

fn restore() -> io::Result<()> {
    restore_to(&mut io::stdout())
}

/// Leaves the TUI's modes once. Every step is tried, even after one fails, so a failed
/// `disable_raw_mode` still leaves the alternate screen.
fn restore_to(out: &mut impl Write) -> io::Result<()> {
    if !ACTIVE.swap(false, Ordering::SeqCst) {
        return Ok(());
    }
    let paste = execute!(out, DisableBracketedPaste);
    let raw = disable_raw_mode();
    let screen = execute!(out, LeaveAlternateScreen, Show);
    raw.and(screen).and(paste)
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
    let editor = std::env::var("VISUAL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("EDITOR")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| if cfg!(windows) { "notepad" } else { "vi" }.to_string());
    run_editor_with(&editor, req)
}

/// The command that runs `editor` on `path`. On unix it goes through `sh`, as git runs it, so
/// that the variable may hold quoted arguments or a path with spaces (`emacsclient -a ''`).
fn editor_command(editor: &str, path: &Path) -> Command {
    #[cfg(unix)]
    {
        let mut c = Command::new("sh");
        c.arg("-c")
            .arg(format!("{editor} \"$@\""))
            .arg(editor)
            .arg(path);
        c
    }
    #[cfg(not(unix))]
    {
        let mut parts = editor.split_whitespace();
        let mut c = Command::new(parts.next().unwrap_or("notepad"));
        c.args(parts).arg(path);
        c
    }
}

/// Runs `editor` on a temporary file holding the request's text, and returns the text saved.
fn run_editor_with(editor: &str, req: &EditorRequest) -> Result<String, String> {
    let n = EDIT_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "matyan-edit-{}-{}-{n}.{}",
        std::process::id(),
        now_ms(),
        req.extension
    ));
    {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        // The temporary directory may be shared: only this user may read the text.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut f = o
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        f.write_all(req.text.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let status = editor_command(editor, &path).status();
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
    fn the_terminal_is_restored_once() {
        // The panic hook restores, then the guard's drop: only the first leaves the screen.
        ACTIVE.store(true, Ordering::SeqCst);
        let mut first = Vec::new();
        restore_to(&mut first).unwrap();
        let first = String::from_utf8(first).unwrap();
        assert!(first.contains("\x1b[?1049l"), "{first:?}");
        assert!(first.contains("\x1b[?2004l"), "{first:?}");
        let mut second = Vec::new();
        restore_to(&mut second).unwrap();
        assert!(second.is_empty(), "{second:?}");
    }

    #[cfg(unix)]
    #[test]
    fn the_editor_runs_through_the_shell_on_a_private_file() {
        let req = EditorRequest {
            text: "before".into(),
            extension: "md",
        };
        // Quoted arguments, as `$EDITOR` may hold them; the "editor" writes the file's mode.
        let editor = r#"sh -c 'ls -l "$1" | cut -c1-10 > "$1"' 'an editor'"#;
        assert_eq!(run_editor_with(editor, &req).unwrap().trim(), "-rw-------");
        let failing = run_editor_with("false", &req).unwrap_err();
        assert!(failing.contains("nothing was saved"), "{failing}");
    }

    #[test]
    fn offsets_parse() {
        assert_eq!(parse_offset("+0400"), Some(240));
        assert_eq!(parse_offset("-0530"), Some(-330));
        assert_eq!(parse_offset("UTC"), None);
    }
}
