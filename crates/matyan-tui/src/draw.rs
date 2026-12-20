//! Drawing helpers on a ratatui [`Buffer`]: text at a position, box lines with titles in the
//! `┌── Title ───┐` style of the mockups, and centered boxes.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use crate::text;

pub const H: &str = "─";
pub const V: &str = "│";

/// Styles used across the screens.
pub mod style {
    use super::*;

    pub fn normal() -> Style {
        Style::default()
    }
    pub fn bold() -> Style {
        Style::default().add_modifier(Modifier::BOLD)
    }
    pub fn dim() -> Style {
        Style::default().fg(Color::DarkGray)
    }
    pub fn selected() -> Style {
        Style::default().add_modifier(Modifier::REVERSED)
    }
    pub fn red() -> Style {
        Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
    }
    pub fn yellow() -> Style {
        Style::default().fg(Color::Yellow)
    }
    pub fn title() -> Style {
        Style::default().add_modifier(Modifier::BOLD)
    }
    pub fn border() -> Style {
        Style::default().fg(Color::Gray)
    }
    pub fn marker() -> Style {
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD)
    }
    pub fn added() -> Style {
        Style::default().fg(Color::Green)
    }
    pub fn removed() -> Style {
        Style::default().fg(Color::Red)
    }
}

/// Writes `s` at `(x, y)`, at most `w` cells, cut with `…`. Returns the width written.
pub fn put(buf: &mut Buffer, x: u16, y: u16, s: &str, w: u16, st: Style) -> u16 {
    if w == 0 || !buf.area.contains((x, y).into()) {
        return 0;
    }
    let cut = text::truncate(&text::clean(s), usize::from(w));
    let (end, _) = buf.set_stringn(x, y, &cut, usize::from(w), st);
    end - x
}

/// Fills `w` cells at `(x, y)` with spaces in a style. The cells are reset first: a box drawn
/// over the screen must not keep the colors and modifiers (a reversed selection, bold) of what
/// was under it, which `set_style` alone would merge with its own.
pub fn fill(buf: &mut Buffer, x: u16, y: u16, w: u16, st: Style) {
    for i in 0..w {
        if let Some(c) = buf.cell_mut((x.saturating_add(i), y)) {
            c.reset();
            c.set_symbol(" ").set_style(st);
        }
    }
}

/// Sets the style of `w` cells at `(x, y)`, keeping their symbols.
pub fn restyle(buf: &mut Buffer, x: u16, y: u16, w: u16, st: Style) {
    for i in 0..w {
        if let Some(c) = buf.cell_mut((x + i, y)) {
            c.set_style(st);
        }
    }
}

fn sym(buf: &mut Buffer, x: u16, y: u16, s: &str, st: Style) {
    if let Some(c) = buf.cell_mut((x, y)) {
        c.set_symbol(s).set_style(st);
    }
}

/// A horizontal border line from `x` to `x + w - 1`: `left`, `─`s, `right`, with column
/// junctions `junction` at the given absolute x positions, and an optional title after two
/// `─`s: `├── Title ────┤`.
#[allow(clippy::too_many_arguments)]
pub fn hline(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    w: u16,
    left: &str,
    right: &str,
    junction: &str,
    junctions: &[u16],
    title: Option<&str>,
) {
    if w < 2 {
        return;
    }
    let st = style::border();
    sym(buf, x, y, left, st);
    for i in 1..w - 1 {
        sym(buf, x + i, y, H, st);
    }
    sym(buf, x + w - 1, y, right, st);
    for &j in junctions {
        if j > x && j < x + w - 1 {
            sym(buf, j, y, junction, st);
        }
    }
    if let Some(t) = title {
        title_at(buf, x + 1, y, w.saturating_sub(2), t);
    }
}

/// Writes a border title `── Title ` starting at `x`, within `w` cells.
pub fn title_at(buf: &mut Buffer, x: u16, y: u16, w: u16, t: &str) {
    if w < 6 {
        return;
    }
    put(buf, x + 2, y, &format!(" {t} "), w - 3, style::title());
}

/// Vertical border cells at `x` from `y0` to `y1` (exclusive).
pub fn vline(buf: &mut Buffer, x: u16, y0: u16, y1: u16) {
    for y in y0..y1 {
        sym(buf, x, y, V, style::border());
    }
}

/// A box around `r` with an optional title on its top line. Clears the inside.
pub fn boxed(buf: &mut Buffer, r: Rect, title: Option<&str>) {
    if r.width < 2 || r.height < 2 {
        return;
    }
    for y in r.y..r.bottom() {
        fill(buf, r.x, y, r.width, style::normal());
    }
    hline(buf, r.x, r.y, r.width, "┌", "┐", "┬", &[], title);
    hline(buf, r.x, r.bottom() - 1, r.width, "└", "┘", "┴", &[], None);
    vline(buf, r.x, r.y + 1, r.bottom() - 1);
    vline(buf, r.right() - 1, r.y + 1, r.bottom() - 1);
}

/// A rectangle of `w` × `h` centered in `area` (clamped to it).
pub fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}

/// A box with lines of text inside, one cell of padding on the left, centered in `area`.
/// `width` is the outer width; `None` sizes it to the content.
pub fn text_box(
    buf: &mut Buffer,
    area: Rect,
    title: &str,
    lines: &[(String, Style)],
    width: Option<u16>,
) -> Rect {
    let content = lines
        .iter()
        .map(|(l, _)| text::width(l))
        .max()
        .unwrap_or(0)
        .max(text::width(title) + 2);
    let w = width.unwrap_or((content + 4).min(usize::from(u16::MAX)) as u16);
    let h = (lines.len() + 2).min(usize::from(u16::MAX)) as u16;
    let r = centered(area, w, h);
    boxed(buf, r, Some(title));
    for (i, (l, st)) in lines.iter().enumerate() {
        let y = r.y + 1 + i as u16;
        if y >= r.bottom() - 1 {
            break;
        }
        put(buf, r.x + 2, y, l, r.width.saturating_sub(3), *st);
    }
    r
}

/// The text of a buffer, one string per row, with the box-drawing characters turned into the
/// ASCII of the mockups (`+`, `-`, `|`), `…` into `~`, and trailing spaces cut.
pub fn ascii_lines(buf: &Buffer) -> Vec<String> {
    let area = buf.area;
    let mut out = Vec::new();
    for y in area.y..area.bottom() {
        let mut line = String::new();
        for x in area.x..area.right() {
            let s = buf[(x, y)].symbol();
            line.push_str(match s {
                "┌" | "┐" | "└" | "┘" | "├" | "┤" | "┬" | "┴" | "┼" => "+",
                "─" => "-",
                "│" => "|",
                "…" => "~",
                other => other,
            });
        }
        out.push(line.trim_end().to_string());
    }
    out
}
