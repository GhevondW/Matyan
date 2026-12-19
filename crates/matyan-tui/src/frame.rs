//! The frame every screen shares (ui.md section 2): the title bar, the red banner, the toast
//! line, the status bar and the key hints. Also the trust and invalid-data screens
//! (section 10), which replace the whole frame.

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::{App, Mode, Screen};
use crate::backend::UiBackend;
use crate::draw::{self, style};
use crate::model::{DataMode, InvalidData, TrustInfo};
use crate::text;

pub(crate) fn render<B: UiBackend>(app: &App<B>, f: &mut Frame<'_>) {
    let area = f.area();
    let buf = f.buffer_mut();
    render_buf(app, buf, area);
}

pub(crate) fn render_buf<B: UiBackend>(app: &App<B>, buf: &mut Buffer, area: Rect) {
    if area.height < 4 || area.width < 20 {
        draw::put(
            buf,
            area.x,
            area.y,
            "matyan ui needs at least 80x24",
            area.width,
            style::bold(),
        );
        return;
    }
    match &app.mode {
        Mode::Trust(info) => return render_trust(buf, area, info),
        Mode::Invalid(data) => return render_invalid(buf, area, data),
        Mode::Broken(msg) => return render_broken(buf, area, msg),
        Mode::Open => {}
    }
    let mut y = area.y;
    title_bar(app, buf, Rect { height: 1, ..area });
    y += 1;
    if let Some(n) = app.snap.status.remote_invalid {
        let msg = format!(
            " The remote has {}; nothing was merged and local data is safe. Run matyan doctor.",
            text::count(n, "invalid change file", "invalid change files")
        );
        draw::fill(buf, area.x, y, area.width, style::red());
        draw::put(buf, area.x, y, &msg, area.width, style::red());
        y += 1;
    }
    let toast_h = u16::from(app.toast.is_some());
    let foot = 2 + toast_h;
    let body = Rect {
        x: area.x,
        y,
        width: area.width,
        height: area.bottom().saturating_sub(y + foot),
    };
    match app.stack.last() {
        None => crate::board::render(app, buf, body),
        Some(Screen::Detail(d)) => crate::detail::render(app, d, buf, body),
        Some(Screen::Inbox) => crate::inbox::render(app, buf, body),
        Some(Screen::Review(r)) => crate::review::render(app, r, buf, body),
    }
    let mut fy = body.bottom();
    if let Some(t) = &app.toast {
        draw::put(
            buf,
            area.x,
            fy,
            &format!(" {}", t.text),
            area.width,
            style::yellow(),
        );
        fy += 1;
    }
    status_bar(
        app,
        buf,
        Rect {
            y: fy,
            height: 1,
            ..area
        },
    );
    let hints = match app.stack.last() {
        None => crate::board::HINTS.to_string(),
        Some(Screen::Detail(_)) => crate::detail::HINTS.to_string(),
        Some(Screen::Inbox) => crate::inbox::HINTS.to_string(),
        Some(Screen::Review(r)) => crate::review::hints(r),
    };
    let hy = fy + 1;
    draw::put(
        buf,
        area.x,
        hy,
        &format!(" {hints}"),
        area.width,
        style::dim(),
    );
    if let Some(Screen::Review(r)) = app.stack.last()
        && r.rows
            .get(r.cursor)
            .is_some_and(|row| row.c.kind == crate::model::ConflictKind::Desc)
    {
        // Show which description view is on.
        let names = [
            "side by side",
            "merged with markers",
            "diff against the base",
        ];
        let cur = match r.view {
            crate::review::DescView::SideBySide => 0,
            crate::review::DescView::Markers => 1,
            crate::review::DescView::Diff => 2,
        };
        let line = format!(" {hints}");
        if let Some(pos) = line.find(names[cur]) {
            let x = area.x + text::width(&line[..pos]) as u16;
            draw::restyle(buf, x, hy, text::width(names[cur]) as u16, style::bold());
        }
    }
    crate::dialogs::render(app, buf, area);
}

/// The inbox counts: `inbox: 1 ask, 3 conflicts, 2 review`.
fn inbox_counts<B: UiBackend>(app: &App<B>) -> String {
    let i = &app.snap.inbox;
    format!(
        "inbox: {}, {}, {} review",
        text::count(i.asks.len(), "ask", "asks"),
        text::count(i.conflicts.len(), "conflict", "conflicts"),
        i.review.len()
    )
}

fn title_bar<B: UiBackend>(app: &App<B>, buf: &mut Buffer, area: Rect) {
    let p = &app.snap.project;
    let (screen, right) = match app.stack.last() {
        None => ("BOARD".to_string(), inbox_counts(app)),
        Some(Screen::Detail(d)) => (format!("TICKET {}", d.id), inbox_counts(app)),
        Some(Screen::Inbox) => ("INBOX".to_string(), inbox_counts(app)),
        Some(Screen::Review(r)) => crate::review::title(app, r),
    };
    let left_head = format!(" {} ({})  ", p.project, p.prefix);
    let w = usize::from(area.width);
    let rw = text::width(&right);
    let room = w.saturating_sub(text::width(&left_head) + rw + 2);
    let screen = text::truncate(&screen, room);
    draw::put(buf, area.x, area.y, &left_head, area.width, style::bold());
    let sx = area.x + text::width(&left_head) as u16;
    draw::put(
        buf,
        sx,
        area.y,
        &screen,
        area.width.saturating_sub(sx - area.x),
        style::bold(),
    );
    if rw < w {
        let rx = area.x + (w - rw) as u16;
        draw::put(buf, rx, area.y, &right, rw as u16, Style::default());
    }
}

/// The segments of the status bar, in order, with their styles. `routine` marks the ones that
/// are dropped when the line doesn't fit.
fn segments<B: UiBackend>(app: &App<B>) -> Vec<(String, Style, bool)> {
    let s = &app.snap.status;
    let mut out: Vec<(String, Style, bool)> = Vec::new();
    if s.mode != DataMode::Dir {
        out.push((format!("pending {}", s.pending), Style::default(), true));
    }
    let has_remote = s.remote.is_some() && s.mode != DataMode::Dir;
    if has_remote {
        match (s.ahead, s.behind) {
            (Some(a), Some(b)) => {
                out.push((format!("ahead {a}, behind {b}"), Style::default(), true))
            }
            _ => out.push(("not fetched yet".into(), Style::default(), true)),
        }
        match s.last_fetch_ms {
            Some(t) => out.push((
                format!(
                    "last fetch {} ago",
                    text::duration(app.now_ms.saturating_sub(t))
                ),
                Style::default(),
                true,
            )),
            None => out.push(("never fetched".into(), Style::default(), true)),
        }
    }
    if app.sync.running {
        let step = if app.sync.step.is_empty() {
            "starting"
        } else {
            &app.sync.step
        };
        out.push((format!("syncing: {step}"), style::bold(), false));
    }
    if s.mode == DataMode::Dir {
        out.push(("dir: no sync".into(), Style::default(), true));
    } else if s.remote.is_none() {
        out.push(("no remote".into(), Style::default(), true));
    }
    if app.read_only || !s.trusted {
        out.push(("UNTRUSTED: read-only".into(), style::red(), false));
    }
    if s.remote_invalid.is_some() {
        out.push(("REMOTE INVALID".into(), style::red(), false));
    }
    if s.clock_skew {
        out.push(("clock skew".into(), style::yellow(), false));
    }
    if s.agent_mode {
        out.push(("agent mode".into(), Style::default(), false));
    }
    match app.stack.last() {
        None => {
            for seg in crate::board::status_segment(app) {
                out.push((seg, Style::default(), false));
            }
        }
        Some(Screen::Review(r)) => {
            out.push((crate::review::status_segment(r), Style::default(), false));
        }
        _ => {}
    }
    out
}

fn status_bar<B: UiBackend>(app: &App<B>, buf: &mut Buffer, area: Rect) {
    let mut segs = segments(app);
    let total = |segs: &[(String, Style, bool)]| {
        1 + segs.iter().map(|(s, _, _)| text::width(s)).sum::<usize>()
            + 3 * segs.len().saturating_sub(1)
    };
    if total(&segs) > usize::from(area.width) {
        // Keep the alarms and the screen's own segment; drop the routine ones.
        segs.retain(|(_, _, routine)| !routine);
    }
    let mut x = area.x + 1;
    for (i, (s, st, _)) in segs.iter().enumerate() {
        if i > 0 {
            x += draw::put(
                buf,
                x,
                area.y,
                " | ",
                area.right().saturating_sub(x),
                Style::default(),
            );
        }
        x += draw::put(buf, x, area.y, s, area.right().saturating_sub(x), *st);
    }
}

fn render_trust(buf: &mut Buffer, area: Rect, info: &TrustInfo) {
    let w = 77u16.min(area.width);
    let tw = usize::from(w) - 6;
    let mut lines: Vec<(String, Style)> = vec![
        (
            format!("project   {} (prefix {})", info.project, info.prefix),
            Style::default(),
        ),
        (format!("manifest  {}", info.manifest), Style::default()),
        (format!("data      {}", info.data), Style::default()),
        (
            format!("remote    {}", info.remote.as_deref().unwrap_or("none")),
            Style::default(),
        ),
        (format!("tickets   {}", info.tickets), Style::default()),
    ];
    match &info.context {
        Some(ctx) if !ctx.trim().is_empty() => {
            lines.push((
                "context given to agents (first lines):".into(),
                style::bold(),
            ));
            let wrapped = text::wrap(ctx.trim(), tw);
            let more = wrapped.len() > 2;
            for (i, l) in wrapped.into_iter().take(2).enumerate() {
                let l = if i == 1 && more {
                    format!("{l} ...")
                } else {
                    l
                };
                lines.push((format!("  {l}"), Style::default()));
            }
        }
        _ => lines.push(("context given to agents: none".into(), Style::default())),
    }
    lines.push((String::new(), Style::default()));
    lines.push((
        "y trust it    r read-only for now    q quit".into(),
        style::bold(),
    ));
    draw::text_box(
        buf,
        area,
        "This project is not trusted on this machine",
        &lines,
        Some(w),
    );
}

fn render_invalid(buf: &mut Buffer, area: Rect, data: &InvalidData) {
    let w = 77u16.min(area.width);
    let tw = usize::from(w) - 4;
    let mut lines: Vec<(String, Style)> = Vec::new();
    let head = format!(
        "{} under ops/ {} invalid. Matyan doesn't open data that might not fold the same way on \
         every machine. Nothing was changed.",
        text::count(data.files.len(), "file", "files"),
        if data.files.len() == 1 { "is" } else { "are" }
    );
    for l in text::wrap(&head, tw) {
        lines.push((l, Style::default()));
    }
    lines.push((String::new(), Style::default()));
    for f in &data.files {
        lines.push((f.path.clone(), style::bold()));
        for l in text::wrap(&f.reason, tw.saturating_sub(2)) {
            lines.push((format!("  {l}"), Style::default()));
        }
    }
    lines.push((String::new(), Style::default()));
    let tail = text::wrap(
        "Details: matyan doctor. Set aside local-only files: matyan doctor --quarantine.",
        tw,
    );
    let keys = "r re-check   q quit";
    let n = tail.len();
    for (i, l) in tail.into_iter().enumerate() {
        if i + 1 == n {
            // The keys on the last line, at the right (with the margin of ui.md section 10).
            let room = tw.saturating_sub(5);
            let pad = room.saturating_sub(text::width(&l) + text::width(keys));
            lines.push((
                format!("{l}{}{keys}", " ".repeat(pad.max(3))),
                Style::default(),
            ));
        } else {
            lines.push((l, Style::default()));
        }
    }
    draw::text_box(
        buf,
        area,
        "Project data failed validation: not opened",
        &lines,
        Some(w),
    );
}

fn render_broken(buf: &mut Buffer, area: Rect, msg: &str) {
    let w = 77u16.min(area.width);
    let mut lines: Vec<(String, Style)> = text::wrap(msg, usize::from(w) - 4)
        .into_iter()
        .map(|l| (l, Style::default()))
        .collect();
    lines.push((String::new(), Style::default()));
    lines.push(("r try again   q quit".into(), style::bold()));
    draw::text_box(
        buf,
        area,
        "The project could not be opened",
        &lines,
        Some(w),
    );
}
