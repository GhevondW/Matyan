//! Text helpers: display width, cutting with `…`, word wrap, and the time formats of ui.md.

use matyan_core::hlc::DateTime;
use ratatui::text::Span;
use serde_json::Value;

/// The display width of a string, in terminal cells.
pub fn width(s: &str) -> usize {
    Span::raw(s).width()
}

fn char_width(c: char) -> usize {
    let mut b = [0u8; 4];
    Span::raw(&*c.encode_utf8(&mut b)).width()
}

/// Makes text safe to draw on one line: tabs become spaces, other control characters go.
pub fn clean(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// Cuts `s` to at most `w` cells, ending with `…` when something was cut.
pub fn truncate(s: &str, w: usize) -> String {
    if width(s) <= w {
        return s.to_string();
    }
    if w == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = char_width(c);
        if used + cw + 1 > w {
            break;
        }
        out.push(c);
        used += cw;
    }
    let trimmed = out.trim_end().len();
    out.truncate(trimmed);
    out.push('…');
    out
}

/// `truncate`, then pads with spaces to exactly `w` cells.
pub fn pad(s: &str, w: usize) -> String {
    let mut out = truncate(s, w);
    let used = width(&out);
    out.extend(std::iter::repeat_n(' ', w.saturating_sub(used)));
    out
}

/// Pads with spaces to at least `w` cells, never cutting.
pub fn pad_min(s: &str, w: usize) -> String {
    let mut out = s.to_string();
    out.extend(std::iter::repeat_n(' ', w.saturating_sub(width(s))));
    out
}

/// Word-wraps text to `w` cells per line. Each input line wraps on its own; continuation lines
/// keep the line's indentation, plus two cells after a list marker (`- `, `* `).
pub fn wrap(text: &str, w: usize) -> Vec<String> {
    let w = w.max(1);
    let mut out = Vec::new();
    for raw in text.split('\n') {
        let line = clean(raw.strip_suffix('\r').unwrap_or(raw));
        if width(&line) <= w {
            out.push(line);
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        let rest = &line[indent..];
        let hanging = if rest.starts_with("- ") || rest.starts_with("* ") {
            indent + 2
        } else {
            indent
        };
        let hanging = if hanging >= w { 0 } else { hanging };
        let mut cur = " ".repeat(indent.min(w.saturating_sub(1)));
        let mut cur_has_word = false;
        for word in rest.split(' ').filter(|s| !s.is_empty()) {
            let sep = usize::from(cur_has_word);
            if width(&cur) + sep + width(word) <= w {
                if cur_has_word {
                    cur.push(' ');
                }
                cur.push_str(word);
                cur_has_word = true;
                continue;
            }
            if cur_has_word {
                out.push(std::mem::replace(&mut cur, " ".repeat(hanging)));
            }
            // A word wider than the line is split by cells.
            let mut word = word.to_string();
            while width(&cur) + width(&word) > w {
                let room = w - width(&cur);
                let (head, tail) = split_at_width(&word, room.max(1));
                cur.push_str(&head);
                out.push(std::mem::replace(&mut cur, " ".repeat(hanging)));
                word = tail;
            }
            cur.push_str(&word);
            cur_has_word = true;
        }
        if cur_has_word || out.is_empty() {
            out.push(cur);
        }
    }
    out
}

fn split_at_width(s: &str, w: usize) -> (String, String) {
    let mut head = String::new();
    let mut used = 0;
    let mut chars = s.chars().peekable();
    while let Some(&c) = chars.peek() {
        let cw = char_width(c);
        if used + cw > w && !head.is_empty() {
            break;
        }
        head.push(c);
        used += cw;
        chars.next();
    }
    (head, chars.collect())
}

/// A duration for the status bar: `45s`, `12m`, `1h05m`, `3d04h`.
pub fn duration(ms: u64) -> String {
    let s = ms / 1000;
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else if s < 86_400 {
        format!("{}h{:02}m", s / 3600, s / 60 % 60)
    } else {
        format!("{}d{:02}h", s / 86_400, s / 3600 % 24)
    }
}

/// The local date and time of a UTC instant, with an offset from UTC in minutes.
pub fn local(ms: u64, tz_offset_min: i32) -> DateTime {
    let shifted = ms as i64 + i64::from(tz_offset_min) * 60_000;
    DateTime::from_ms(shifted.max(0) as u64)
}

/// `12-20 09:12`.
pub fn month_day_time(ms: u64, tz: i32) -> String {
    let d = local(ms, tz);
    format!("{:02}-{:02} {:02}:{:02}", d.month, d.day, d.hour, d.minute)
}

/// `2026-12-20 09:41`.
pub fn date_time(ms: u64, tz: i32) -> String {
    let d = local(ms, tz);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        d.year, d.month, d.day, d.hour, d.minute
    )
}

/// `08:50`.
pub fn time(ms: u64, tz: i32) -> String {
    let d = local(ms, tz);
    format!("{:02}:{:02}", d.hour, d.minute)
}

/// The short ask ID of mcp.md section 4.2: `q-` and the first 8 hex characters of the change
/// ID, then `.<index>` if the op index is not 0.
pub fn short_ask(op: &str) -> String {
    let (change, index) = op.split_once('/').unwrap_or((op, "0"));
    let head: String = change.chars().take(8).collect();
    if index == "0" {
        format!("q-{head}")
    } else {
        format!("q-{head}.{index}")
    }
}

/// A short form of a note ID: the first 8 characters of its change, or `rev:` and 8.
pub fn short_note(id: &str) -> String {
    match id.strip_prefix("rev:") {
        Some(change) => format!("rev:{}", change.chars().take(8).collect::<String>()),
        None => id.chars().take(8).collect(),
    }
}

/// A field value as the screens show it: strings without quotes, `null` as `(none)`.
pub fn value(v: &Value) -> String {
    match v {
        Value::Null => "(none)".into(),
        Value::String(s) => clean(s),
        other => other.to_string(),
    }
}

/// A field value as an op shows it in the save confirmation: canonical JSON.
pub fn json(v: &Value) -> String {
    v.to_string()
}

/// Plural helper: `1 change`, `2 changes`.
pub fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("{n} {one}")
    } else {
        format!("{n} {many}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_with_ellipsis() {
        assert_eq!(truncate("Merge3 test vectors", 16), "Merge3 test vec…");
        assert_eq!(truncate("Import tasks", 16), "Import tasks");
        assert_eq!(pad("ab", 4), "ab  ");
        assert_eq!(truncate("abc", 0), "");
    }

    #[test]
    fn wraps_words_with_hanging_indent() {
        assert_eq!(
            wrap(
                "Generate HLCs as in format.md section 5, under the write lock.",
                33
            ),
            vec![
                "Generate HLCs as in format.md",
                "section 5, under the write lock."
            ]
        );
        assert_eq!(
            wrap("- [x] skew warning in doctor and status", 33),
            vec!["- [x] skew warning in doctor and", "  status"]
        );
        assert_eq!(wrap("", 10), vec![""]);
        assert_eq!(wrap("a\n\nb", 10), vec!["a", "", "b"]);
        assert_eq!(wrap("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
    }

    #[test]
    fn durations_and_times() {
        assert_eq!(duration(12 * 60_000), "12m");
        assert_eq!(duration(65 * 60_000), "1h05m");
        assert_eq!(duration(5_000), "5s");
        assert_eq!(duration(2 * 86_400_000 + 3 * 3_600_000), "2d03h");
        // 2026-12-20T09:12:00Z
        let ms = DateTime {
            year: 2026,
            month: 12,
            day: 20,
            hour: 9,
            minute: 12,
            second: 0,
            millis: 0,
        }
        .to_ms()
        .unwrap();
        assert_eq!(month_day_time(ms, 0), "12-20 09:12");
        assert_eq!(date_time(ms, 60), "2026-12-20 10:12");
        assert_eq!(time(ms, -30), "08:42");
    }

    #[test]
    fn short_ask_ids() {
        assert_eq!(
            short_ask("3f9a0c2e11112222333344445555aaaa/0"),
            "q-3f9a0c2e"
        );
        assert_eq!(
            short_ask("3f9a0c2e11112222333344445555aaaa/2"),
            "q-3f9a0c2e.2"
        );
    }
}
