//! Key helpers and the help tables of ui.md section 11.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// A plain character key (shift allowed, no control or alt).
pub fn ch(k: &KeyEvent) -> Option<char> {
    match k.code {
        KeyCode::Char(c)
            if !k
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            Some(c)
        }
        _ => None,
    }
}

/// `Ctrl-<c>`.
pub fn ctrl(k: &KeyEvent, c: char) -> bool {
    k.modifiers.contains(KeyModifiers::CONTROL)
        && matches!(k.code, KeyCode::Char(x) if x.eq_ignore_ascii_case(&c))
}

/// Whether the event is a press (or a repeat): releases are ignored (Windows reports them).
pub fn is_press(k: &KeyEvent) -> bool {
    matches!(k.kind, KeyEventKind::Press | KeyEventKind::Repeat)
}

/// Up, `k`.
pub fn up(k: &KeyEvent) -> bool {
    k.code == KeyCode::Up || ch(k) == Some('k')
}

/// Down, `j`.
pub fn down(k: &KeyEvent) -> bool {
    k.code == KeyCode::Down || ch(k) == Some('j')
}

/// Left, `h`.
pub fn left(k: &KeyEvent) -> bool {
    k.code == KeyCode::Left || ch(k) == Some('h')
}

/// Right, `l`.
pub fn right(k: &KeyEvent) -> bool {
    k.code == KeyCode::Right || ch(k) == Some('l')
}

/// A digit key `0`–`9`.
pub fn digit(k: &KeyEvent) -> Option<u8> {
    ch(k).and_then(|c| c.to_digit(10)).map(|d| d as u8)
}

/// Shift-Tab (crossterm reports it as `BackTab`).
pub fn back_tab(k: &KeyEvent) -> bool {
    k.code == KeyCode::BackTab
}

/// The keys every screen has (ui.md sections 3 and 11).
pub const GLOBAL: &[(&str, &str)] = &[
    ("b", "board"),
    ("i", "inbox"),
    ("!", "conflict review: the first ticket with conflicts"),
    ("/", "filter the board"),
    ("s", "sync"),
    ("r", "refresh now (local, no network)"),
    ("P", "switch project"),
    ("?", "help"),
    ("Esc", "close a box; back one screen"),
    ("q", "back one screen; quit from the board"),
    ("Ctrl-C", "quit"),
    ("arrows, h j k l", "move; g G first and last"),
    ("PgUp PgDn", "scroll a page"),
    ("Tab Shift-Tab", "next or previous section"),
];

pub const BOARD: &[(&str, &str)] = &[
    ("Enter", "open the ticket"),
    ("n", "new ticket"),
    ("m", "move: choose a status"),
    ("[ ]", "previous or next status"),
    ("p 0-4", "set the priority"),
    ("C", "claim or release"),
    ("D", "delete"),
    (".", "show or hide DONE and CANCELLED"),
    (
        "/",
        "filter: words, l:<label> t:<type> @me @none @<actor> ! ? deleted",
    ),
];

pub const DETAIL: &[(&str, &str)] = &[
    ("e", "edit the description in the editor"),
    ("E", "edit the whole ticket in the editor"),
    ("t", "title"),
    ("m [ ]", "status"),
    ("p 0-4", "priority"),
    ("a", "assignee (empty clears it)"),
    ("l", "labels: +x -y, or a list"),
    ("d", "dependencies: +<id> -<id>"),
    ("L", "links: +kind:target -kind:target"),
    ("c", "comment"),
    ("C", "claim or release"),
    ("R", "review this ticket's conflicts"),
    ("D U", "delete; restore"),
    ("y", "copy the ticket ID"),
    ("Tab j k", "sections; scroll; Enter opens a note or an ask"),
];

pub const REVIEW: &[(&str, &str)] = &[
    ("o t", "take ours, take theirs"),
    ("1-9", "take candidate n"),
    ("m", "keep merged (claims: dismiss)"),
    ("e", "edit the value"),
    ("D", "delete the ticket"),
    ("u", "undo the row's choice"),
    ("M", "keep all"),
    ("w", "save"),
    ("v", "description view"),
    ("f", "force-release (claim)"),
    ("x", "remove a dependency (cycle)"),
    ("] [", "next or previous ticket"),
];

pub const INBOX: &[(&str, &str)] = &[
    (
        "Enter",
        "answer the ask; review the conflict; open the ticket",
    ),
    ("a", "approve the ticket in review"),
    ("R", "return the ticket in review, with a comment"),
    ("M", "keep every listed conflict"),
    ("O T", "take ours, theirs, for every listed conflict"),
    ("o", "open the ticket the ask names"),
];
