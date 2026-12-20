//! Output conventions (cli.md sections 1, 4 and 5): the three formats, the JSON envelope,
//! notices, errors and exit codes.

use std::io::Write;

use matyan_engine::{Error, ErrorCode, Warning};
use serde_json::{Map, Value, json};

/// The output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Human,
    Compact,
    Json,
}

/// A notice as the JSON envelope carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeOut {
    pub kind: String,
    pub subject: Option<String>,
    pub message: String,
    /// The exact compact line (mcp.md 4.5), when the kind has its own form.
    pub line: Option<String>,
}

impl NoticeOut {
    pub fn to_json(&self) -> Value {
        json!({"kind": self.kind, "subject": self.subject, "message": self.message})
    }
}

fn notices_json(ns: &[NoticeOut]) -> Value {
    Value::Array(ns.iter().map(NoticeOut::to_json).collect())
}

impl From<Warning> for NoticeOut {
    fn from(w: Warning) -> Self {
        NoticeOut {
            kind: w.kind,
            subject: w.subject,
            message: w.message,
            line: None,
        }
    }
}

/// What a command produced.
pub struct Output {
    /// The JSON payload keys (cli.md 5.1).
    pub json: Map<String, Value>,
    /// The human format.
    pub human: String,
    /// The compact format; `None` uses the human format (commands without an MCP twin).
    pub compact: Option<String>,
    /// For `--quiet`: only IDs.
    pub quiet: Option<String>,
    /// The exit code (0 unless the command says otherwise, as `doctor` does).
    pub exit: i32,
    /// What the compact body showed (conflicts, answered asks): delivered, so not notified
    /// again (mcp.md 4.5).
    pub shown: matyan_engine::compact::Shown,
    /// Description heads the session now has as bases (mcp.md 3.6), by ticket.
    pub desc_bases: Vec<(String, Option<String>)>,
}

impl Output {
    pub fn new(json: Value, human: impl Into<String>) -> Self {
        Output {
            json: match json {
                Value::Object(m) => m,
                other => {
                    let mut m = Map::new();
                    m.insert("value".into(), other);
                    m
                }
            },
            human: human.into(),
            compact: None,
            quiet: None,
            exit: 0,
            shown: Default::default(),
            desc_bases: Vec::new(),
        }
    }

    pub fn shown(mut self, shown: matyan_engine::compact::Shown) -> Self {
        self.shown = shown;
        self
    }

    pub fn desc_base(mut self, ticket: impl Into<String>, head: Option<String>) -> Self {
        self.desc_bases.push((ticket.into(), head));
        self
    }

    pub fn compact(mut self, text: impl Into<String>) -> Self {
        self.compact = Some(text.into());
        self
    }

    pub fn quiet(mut self, text: impl Into<String>) -> Self {
        self.quiet = Some(text.into());
        self
    }

    pub fn exit(mut self, code: i32) -> Self {
        self.exit = code;
        self
    }
}

/// The MCP tools whose calls a hint may spell out (mcp.md section 5).
const TOOLS: [&str; 12] = [
    "claim",
    "release",
    "update",
    "create",
    "comment",
    "handoff",
    "next",
    "get",
    "search",
    "resume",
    "ask_human",
    "sync",
];

/// A word of a suggested command: as is, or in double quotes when it has spaces or quotes.
fn hint_word(s: &str) -> String {
    if !s.is_empty() && !s.contains(|c: char| c.is_whitespace() || c == '"' || c == '\'') {
        s.to_string()
    } else {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

fn hint_scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(hint_word(s)),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The CLI command that makes the MCP call `tool` with `args` (cli.md section 7: the
/// parameters become flags). `src` is the call's text, for the order of its keys.
fn cli_command(tool: &str, args: &Map<String, Value>, src: &str) -> Option<String> {
    let cmd = match tool {
        "get" => "show",
        "ask_human" => "ask",
        t => t,
    };
    let positional: &[&str] = match cmd {
        "create" => &["title"],
        "comment" | "handoff" => &["id", "body"],
        "ask" => &["question"],
        "search" => &["query"],
        _ => &["id"],
    };
    let mut parts = vec!["matyan".to_string(), cmd.to_string()];
    for p in positional {
        if let Some(v) = args.get(*p) {
            parts.push(hint_scalar(v)?);
        }
    }
    let mut keys: Vec<&String> = args
        .keys()
        .filter(|k| !positional.contains(&k.as_str()))
        .collect();
    keys.sort_by_key(|k| src.find(&format!("\"{k}\"")).unwrap_or(usize::MAX));
    for k in keys {
        let v = &args[k];
        let flag = k.replace('_', "-");
        match (cmd, k.as_str(), v) {
            ("update", "deleted", Value::Bool(true)) => parts.push("--delete".into()),
            ("update", "deleted", Value::Bool(false)) => parts.push("--restore".into()),
            // Set edits: `["+x", "-y"]` is `--add-<one> x --rm-<one> y`.
            ("update", "labels" | "deps" | "links", Value::Array(items)) => {
                let one = &flag[..flag.len() - 1];
                for it in items {
                    let s = it.as_str()?;
                    match s.strip_prefix('-') {
                        Some(x) => parts.push(format!("--rm-{one} {}", hint_word(x))),
                        None => parts.push(format!(
                            "--add-{one} {}",
                            hint_word(s.strip_prefix('+').unwrap_or(s))
                        )),
                    }
                }
            }
            (_, "discovered_from", _) => parts.push(format!("--from {}", hint_scalar(v)?)),
            (_, _, Value::Bool(true)) => parts.push(format!("--{flag}")),
            (_, _, Value::Bool(false)) => {}
            (_, _, Value::Array(items)) => {
                for it in items {
                    parts.push(format!("--{flag} {}", hint_scalar(it)?));
                }
            }
            _ => parts.push(format!("--{flag} {}", hint_scalar(v)?)),
        }
    }
    Some(parts.join(" "))
}

/// A hint with its MCP calls as CLI commands: the engine phrases hints for MCP
/// (`claim {"id":"mt-x","takeover":true}`), and a CLI user needs the command that does the same
/// (`matyan claim mt-x --takeover`, as in the example of cli.md section 5.1). Other text stays.
pub fn cli_hint(hint: &str) -> String {
    let mut out = String::new();
    let mut i = 0;
    while let Some(off) = hint[i..].find('{') {
        let at = i + off;
        // The tool name: the word right before " {".
        let tool = hint[i..at].strip_suffix(' ').and_then(|b| {
            let start = b
                .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .map_or(0, |p| p + c_len(b, p));
            TOOLS
                .contains(&&b[start..])
                .then(|| (i + start, b[start..].to_string()))
        });
        let mut stream = serde_json::Deserializer::from_str(&hint[at..]).into_iter::<Value>();
        let call = match (tool, stream.next()) {
            (Some((start, tool)), Some(Ok(Value::Object(args)))) => {
                let end = at + stream.byte_offset();
                cli_command(&tool, &args, &hint[at..end]).map(|c| (start, end, c))
            }
            _ => None,
        };
        match call {
            Some((start, end, c)) => {
                out.push_str(&hint[i..start]);
                out.push_str(&c);
                i = end;
            }
            None => {
                out.push_str(&hint[i..=at]);
                i = at + 1;
            }
        }
    }
    out.push_str(&hint[i..]);
    out
}

/// The length of the character at byte `p` of `s`.
fn c_len(s: &str, p: usize) -> usize {
    s[p..].chars().next().map_or(1, char::len_utf8)
}

/// A compact text whose last `n` lines are the engine's `hint:` lines, with those hints as CLI
/// commands. Only those lines: the lines above can be ticket text.
pub fn cli_hint_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let from = lines.len().saturating_sub(n);
    lines
        .iter()
        .enumerate()
        .map(|(k, l)| match l.strip_prefix("hint: ") {
            Some(h) if k >= from => format!("hint: {}", cli_hint(h)),
            _ => (*l).to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// An error as the CLI shows it: its hint names CLI commands ([`cli_hint`]).
pub fn cli_error(mut e: Error) -> Error {
    e.hint = e.hint.map(|h| cli_hint(&h));
    e
}

/// The exit code of an error code (cli.md section 4).
pub fn exit_code(code: ErrorCode) -> i32 {
    use ErrorCode::*;
    match code {
        Internal => 1,
        Arg => 2,
        NotFound | Ambiguous => 3,
        Deleted | Claimed | NotHolder | HumanOnly | UnknownStatus | Cycle | NoMatch | Choice
        | NotResolvable | Stale | Exists => 4,
        Untrusted => 5,
        InvalidData => 6,
        Sync => 7,
        RemoteInvalid => 8,
        NoProject => 9,
        Locked => 10,
        Aborted => 11,
    }
}

/// Whether a character must not reach a terminal raw: a control character other than a line
/// feed, a tab, or a carriage return before a line feed.
fn unsafe_control(c: char, next: Option<char>) -> bool {
    c.is_control() && c != '\n' && c != '\t' && !(c == '\r' && next == Some('\n'))
}

/// Text for a terminal: control characters shown escaped (`\u{1b}`), so that ticket text from
/// other machines can't move the cursor, rewrite the screen or set the clipboard with escape
/// sequences. Output to a pipe or a file stays byte for byte.
pub fn terminal_text(text: &str, terminal: bool) -> std::borrow::Cow<'_, str> {
    let mut chars = text.chars().peekable();
    let mut out: Option<String> = None;
    let mut at = 0;
    while let Some(c) = chars.next() {
        if terminal && unsafe_control(c, chars.peek().copied()) {
            let o = out.get_or_insert_with(|| text[..at].to_string());
            o.extend(c.escape_default());
        } else if let Some(o) = out.as_mut() {
            o.push(c);
        }
        at += c.len_utf8();
    }
    match out {
        Some(o) => o.into(),
        None => text.into(),
    }
}

/// A line on stderr, made safe for a terminal ([`terminal_text`]).
pub fn eprint_line(line: &str) {
    use std::io::IsTerminal;
    let mut err = std::io::stderr().lock();
    let terminal = err.is_terminal();
    let _ = writeln!(err, "{}", terminal_text(line, terminal));
}

/// Text on stdout, with a final line feed, made safe for a terminal ([`terminal_text`]).
/// Write errors (a closed pipe) are ignored.
pub fn print_stdout(text: &str) {
    use std::io::IsTerminal;
    let mut out = std::io::stdout().lock();
    let terminal = out.is_terminal();
    let text = terminal_text(text, terminal);
    let _ = out.write_all(text.as_bytes());
    if !text.is_empty() && !text.ends_with('\n') {
        let _ = out.write_all(b"\n");
    }
    let _ = out.flush();
}

/// A notice line of mcp.md 4.5: `! <kind>[ <subject>]: <text>`.
pub fn notice_line(n: &NoticeOut) -> String {
    if let Some(l) = &n.line {
        return l.clone();
    }
    // A message that already starts with its kind (the engine's `view_rejected <id>: ...`) is
    // the line's text: the kind is not repeated.
    if !n.kind.is_empty()
        && n.message
            .strip_prefix(n.kind.as_str())
            .is_some_and(|r| r.starts_with([' ', ':']))
    {
        return format!("! {}", n.message);
    }
    match &n.subject {
        Some(s) if !n.message.contains(s.as_str()) => {
            format!("! {} {s}: {}", n.kind, n.message)
        }
        _ => format!("! {}: {}", n.kind, n.message),
    }
}

/// Prints a success.
pub fn print_ok(format: Format, quiet: bool, notices: &[NoticeOut], out: &Output) {
    match format {
        Format::Json => {
            let mut m = Map::new();
            m.insert("ok".into(), Value::Bool(true));
            m.insert("notices".into(), notices_json(notices));
            for (k, v) in &out.json {
                m.insert(k.clone(), v.clone());
            }
            print_stdout(&format!("{}\n", Value::Object(m)));
        }
        Format::Compact if quiet => {
            // `-q` prints only IDs (cli.md section 2), so `id=$(matyan create ... -q)` works for
            // an agent too. The notices still reach the agent, on stderr.
            for n in notices {
                eprint_line(&notice_line(n));
            }
            if let Some(q) = &out.quiet {
                print_stdout(q);
            }
        }
        Format::Compact => {
            // The notices come arranged (order, cap, held line) by main.rs.
            let mut text = String::new();
            for n in notices {
                text.push_str(&notice_line(n));
                text.push('\n');
            }
            text.push_str(out.compact.as_deref().unwrap_or(&out.human));
            print_stdout(&text);
        }
        Format::Human => {
            for n in notices {
                eprint_line(&format!("warning: {}", n.message));
            }
            if quiet {
                if let Some(q) = &out.quiet {
                    print_stdout(q);
                }
            } else {
                print_stdout(&out.human);
            }
        }
    }
}

/// Prints an error and returns the exit code.
pub fn print_err(
    format: Format,
    notices: &[NoticeOut],
    e: &Error,
    compact_text: Option<String>,
) -> i32 {
    match format {
        Format::Json => {
            let mut err = Map::new();
            err.insert("code".into(), json!(e.code_str()));
            err.insert("message".into(), json!(e.message));
            err.insert("hint".into(), json!(e.hint));
            if !e.matches.is_empty() {
                err.insert("matches".into(), json!(e.matches));
            }
            if !e.invalid_files.is_empty() {
                err.insert("files".into(), json!(e.invalid_files));
            }
            let mut m = Map::new();
            m.insert("ok".into(), Value::Bool(false));
            m.insert("notices".into(), notices_json(notices));
            m.insert("error".into(), Value::Object(err));
            if let Some(cur) = &e.current {
                m.insert("current".into(), json!(cur));
            }
            if let Some(s) = &e.sync {
                m.insert("sync".into(), json!(s));
            }
            print_stdout(&format!("{}\n", Value::Object(m)));
        }
        Format::Compact => {
            let mut text = String::new();
            for n in notices {
                text.push_str(&notice_line(n));
                text.push('\n');
            }
            text.push_str(&compact_text.unwrap_or_else(|| {
                let mut s = format!("error {}: {}", e.code_str(), e.message);
                if let Some(h) = &e.hint {
                    s.push_str(&format!("\nhint: {h}"));
                }
                s
            }));
            print_stdout(&text);
        }
        Format::Human => {
            for n in notices {
                eprint_line(&format!("warning: {}", n.message));
            }
            eprint_line(&format!("error: {}", e.message));
            if let Some(h) = &e.hint {
                eprint_line(&format!("hint: {h}"));
            }
        }
    }
    exit_code(e.code)
}

#[cfg(test)]
mod tests {
    use super::{cli_hint, cli_hint_lines, terminal_text};

    #[test]
    fn a_terminal_gets_control_characters_escaped_and_a_pipe_gets_the_bytes() {
        // A title from another machine that would set the clipboard (OSC 52) and clear the
        // screen; the line feeds, tabs and CRLF of real text stay.
        let title = "Fix it\u{1b}]52;c;ZXZpbA==\u{7}\u{1b}[2J\u{9b}31m\tnow\r\nnext\rover";
        assert_eq!(
            terminal_text(title, true),
            "Fix it\\u{1b}]52;c;ZXZpbA==\\u{7}\\u{1b}[2J\\u{9b}31m\tnow\r\nnext\\rover"
        );
        assert_eq!(terminal_text(title, false), title);
        assert_eq!(terminal_text("plain é\n", true), "plain é\n");
    }

    #[test]
    fn hints_name_cli_commands_instead_of_mcp_calls() {
        assert_eq!(
            cli_hint(r#"if that session has ended, claim {"id":"mt-abc01","takeover":true}"#),
            "if that session has ended, matyan claim mt-abc01 --takeover"
        );
        assert_eq!(
            cli_hint(r#"update {"id":"mt-abc01","deleted":false} restores it"#),
            "matyan update mt-abc01 --restore restores it"
        );
        assert_eq!(
            cli_hint(r#"remove a dependency instead: update {"id":"mt-abc01","deps":["-<id>"]}"#),
            "remove a dependency instead: matyan update mt-abc01 --rm-dep <id>"
        );
        assert_eq!(
            cli_hint(r#"update {"id":"mt-abc01","resolve":["cf-81d0c4a9e2b7"],"choice":"keep"}"#),
            "matyan update mt-abc01 --resolve cf-81d0c4a9e2b7 --choice keep"
        );
        assert_eq!(
            cli_hint(r#"comment {"id":"mt-abc01","body":"two words"}"#),
            r#"matyan comment mt-abc01 "two words""#
        );
        // Not a call of a tool: left as it is.
        for h in [
            "call next for other ready work",
            "move it to review instead, or ask_human",
            r#"the value {"a":1} is kept"#,
            "set {braces} and update {not json",
            "update {",
            "",
        ] {
            assert_eq!(cli_hint(h), h);
        }
    }

    #[test]
    fn only_the_engines_hint_lines_are_rewritten() {
        let text = "mt-abc01 todo p2 Fix\nhint: claim {\"id\":\"mt-abc01\",\"takeover\":true}\n\
                    hint: claim {\"id\":\"mt-abc02\",\"takeover\":true}";
        assert_eq!(
            cli_hint_lines(text, 1),
            "mt-abc01 todo p2 Fix\nhint: claim {\"id\":\"mt-abc01\",\"takeover\":true}\n\
             hint: matyan claim mt-abc02 --takeover"
        );
        assert_eq!(cli_hint_lines(text, 0), text);
    }
}
