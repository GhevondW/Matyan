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

fn print_stdout(text: &str) {
    let mut out = std::io::stdout().lock();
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
                eprintln!("warning: {}", n.message);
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
                eprintln!("warning: {}", n.message);
            }
            eprintln!("error: {}", e.message);
            if let Some(h) = &e.hint {
                eprintln!("hint: {h}");
            }
        }
    }
    exit_code(e.code)
}
