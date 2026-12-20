//! `matyan import` (cli.md section 6.24; milestone M5): the local task files of
//! `tasks/README.md` become tickets, so that Matyan can track itself.
//!
//! [`parse_task`] reads one file strictly by the rules of `tasks/README.md`: the seven
//! frontmatter keys in order, one-line values, double-quoted titles, flow lists, `YYYY-MM-DD`
//! dates, and exactly the four level-2 sections `Goal`, `Acceptance criteria` (a checklist),
//! `Notes` and `Handoff`. CRLF line endings are read as LF.
//!
//! [`Engine::import_tasks`] maps the files onto tickets:
//!
//! | Task file | Ticket |
//! |---|---|
//! | `id` | the link `alias:<id>`, which every command accepts as an ID |
//! | `title`, `status` | `title`, `status` (through the status map; identity by default) |
//! | `milestone` | the label `milestone:<value>` |
//! | `depends_on` | `deps`, each T-ID mapped to its ticket through the files or the aliases |
//! | `created`, `updated` | the extra field `import` (HLCs can't be backdated, format.md 5) |
//! | Goal, Acceptance criteria, Notes | the description, with their headings |
//! | Handoff | a `handoff` note, unless it is empty or `Not started.` |
//!
//! New tickets get `type` `task` and `priority` 2. Each file is one change. A file whose
//! SHA-256 equals the one recorded in its ticket's `import` field is skipped, so a second run
//! writes nothing; a changed file writes only what differs (the file wins).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use matyan_core::{ActorKind, Op, TicketId, TicketState};
use serde::Serialize;
use serde_json::{Value, json};

use crate::diff::{item_value, note_excerpt, set_item};
use crate::dto::WriteDto;
use crate::error::{Error, ErrorCode, Result};
use crate::ids;
use crate::open::Engine;
use crate::settings::{self, ProjectSettings};

/// The frontmatter keys, in their required order (tasks/README.md).
pub const KEYS: [&str; 7] = [
    "id",
    "title",
    "status",
    "milestone",
    "depends_on",
    "created",
    "updated",
];

/// The level-2 sections, in their required order.
pub const SECTIONS: [&str; 4] = ["Goal", "Acceptance criteria", "Notes", "Handoff"];

/// The Handoff text that means "no handoff yet".
pub const NOT_STARTED: &str = "Not started.";

/// The largest description or note body (format.md section 7).
const MAX_TEXT: usize = 65_536;

/// One parsed task file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskFile {
    /// `T-0003`.
    pub id: String,
    pub title: String,
    pub status: String,
    pub milestone: String,
    /// T-IDs, in file order, without duplicates.
    pub depends_on: Vec<String>,
    pub created: String,
    pub updated: String,
    /// The Goal, Acceptance criteria and Notes sections with their headings, ending in one
    /// line feed.
    pub description: String,
    /// The Handoff section's text, or `None` if it is empty or `Not started.`.
    pub handoff: Option<String>,
    /// Hex SHA-256 of the file's text with CRLF read as LF.
    pub sha256: String,
}

impl TaskFile {
    /// The `milestone:<value>` label.
    pub fn milestone_label(&self) -> String {
        format!("milestone:{}", self.milestone)
    }
}

/// Why a file can't be imported, with the 1-based line it concerns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

fn err<T>(line: usize, message: impl Into<String>) -> std::result::Result<T, ParseError> {
    Err(ParseError {
        line,
        message: message.into(),
    })
}

/// `T-` and at least 4 digits.
pub fn is_task_id(s: &str) -> bool {
    s.strip_prefix("T-")
        .is_some_and(|d| d.len() >= 4 && d.bytes().all(|b| b.is_ascii_digit()))
}

/// The number of a task ID, for sorting (`T-0003` -> 3).
fn task_number(s: &str) -> u64 {
    s.strip_prefix("T-")
        .and_then(|d| d.parse().ok())
        .unwrap_or(u64::MAX)
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    if !digits(0..4) || !digits(5..7) || !digits(8..10) {
        return false;
    }
    let month: u32 = s[5..7].parse().unwrap_or(0);
    let day: u32 = s[8..10].parse().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

/// A title as written in the frontmatter: bare, or in double quotes with `\"` and `\\`.
fn parse_title(raw: &str, line: usize) -> std::result::Result<String, ParseError> {
    let title = if let Some(inner) = raw.strip_prefix('"') {
        let Some(inner) = inner.strip_suffix('"') else {
            return err(line, "the title opens a double quote but doesn't close it");
        };
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    other => {
                        return err(
                            line,
                            format!(
                                "unsupported escape \\{} in the title; only \\\" and \\\\",
                                other.map(String::from).unwrap_or_default()
                            ),
                        );
                    }
                },
                '"' => return err(line, "an unescaped \" inside the quoted title"),
                c => out.push(c),
            }
        }
        out
    } else {
        if raw.starts_with('\'') {
            return err(
                line,
                "single-quoted titles are not supported; use double quotes",
            );
        }
        if raw.contains(": ") || raw.contains(" #") {
            return err(
                line,
                "a title that contains \": \" or \" #\" must be in double quotes",
            );
        }
        raw.to_string()
    };
    let n = title.chars().count();
    if n == 0 || n > 200 {
        return err(
            line,
            format!("the title must be 1 to 200 characters, not {n}"),
        );
    }
    if title.chars().any(char::is_control) {
        return err(line, "the title contains a control character");
    }
    Ok(title)
}

/// `[]` or `[T-0001, T-0002]`.
fn parse_deps(raw: &str, line: usize, own: &str) -> std::result::Result<Vec<String>, ParseError> {
    let Some(inner) = raw.strip_prefix('[').and_then(|r| r.strip_suffix(']')) else {
        return err(
            line,
            "depends_on must be a flow list: [] or [T-0001, T-0002]",
        );
    };
    let mut out: Vec<String> = Vec::new();
    if inner.trim().is_empty() {
        return Ok(out);
    }
    for part in inner.split(',') {
        let p = part.trim();
        if !is_task_id(p) {
            return err(line, format!("depends_on: {p:?} is not a task ID (T-NNNN)"));
        }
        if p == own {
            return err(line, format!("{own} depends on itself"));
        }
        if !out.iter().any(|x| x == p) {
            out.push(p.to_string());
        }
    }
    Ok(out)
}

/// Whether a line opens or closes a fenced code block (up to 3 spaces, then ``` or ~~~).
fn is_fence(line: &str) -> bool {
    let t = line.trim_start_matches(' ');
    line.len() - t.len() <= 3 && (t.starts_with("```") || t.starts_with("~~~"))
}

/// Parses a task file by the rules of tasks/README.md.
pub fn parse_task(text: &str) -> std::result::Result<TaskFile, ParseError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let normalized = text.replace("\r\n", "\n");
    let sha256 = matyan_core::canonical::sha256_hex(normalized.as_bytes());
    let lines: Vec<&str> = normalized.split('\n').collect();
    if lines.first() != Some(&"---") {
        return err(1, "the file must start with a --- line (the frontmatter)");
    }
    let mut values: Vec<&str> = Vec::new();
    for (i, key) in KEYS.iter().enumerate() {
        let n = i + 2;
        let Some(line) = lines.get(i + 1) else {
            return err(n, format!("the frontmatter ends before the key `{key}`"));
        };
        if *line == "---" {
            return err(n, format!("the key `{key}` is missing"));
        }
        let Some((k, v)) = line.split_once(':') else {
            return err(n, format!("expected `{key}: <value>`, found {line:?}"));
        };
        if k != *key {
            return if KEYS.contains(&k) {
                err(
                    n,
                    format!("the key `{k}` is out of order; expected `{key}` here"),
                )
            } else {
                err(n, format!("unknown key `{k}`; expected `{key}`"))
            };
        }
        let Some(v) = v.strip_prefix(' ') else {
            return err(
                n,
                format!("`{key}:` must be followed by a space and a value"),
            );
        };
        let v = v.trim_end();
        if v.is_empty() {
            return err(n, format!("`{key}` has no value"));
        }
        values.push(v);
    }
    match lines.get(KEYS.len() + 1) {
        Some(&"---") => {}
        Some(l) => {
            return err(
                KEYS.len() + 2,
                format!("expected the closing --- after `updated`, found {l:?}"),
            );
        }
        None => return err(KEYS.len() + 2, "the frontmatter is not closed with ---"),
    }

    let id = values[0];
    if !is_task_id(id) {
        return err(2, format!("id {id:?} is not a task ID (T-NNNN)"));
    }
    let title = parse_title(values[1], 3)?;
    let status = values[2];
    if !matyan_core::ids::is_name(status) {
        return err(
            4,
            format!("status {status:?} must be a name (^[a-z][a-z0-9_]{{0,31}}$)"),
        );
    }
    let milestone = values[3];
    if milestone.contains(char::is_whitespace)
        || milestone.contains(',')
        || milestone.chars().any(char::is_control)
        || milestone.chars().count() + "milestone:".len() > 64
    {
        return err(
            5,
            format!("milestone {milestone:?} must be one word of at most 54 characters"),
        );
    }
    let depends_on = parse_deps(values[4], 6, id)?;
    for (n, k) in [(7, 5), (8, 6)] {
        if !is_date(values[k]) {
            return err(
                n,
                format!("{} {:?} is not a date (YYYY-MM-DD)", KEYS[k], values[k]),
            );
        }
    }

    // The body: exactly the four sections, in order.
    let body_start = KEYS.len() + 2; // index of the first body line
    let mut heads: Vec<(usize, &str)> = Vec::new(); // (line index, section name)
    let mut fenced = false;
    for (i, line) in lines.iter().enumerate().skip(body_start) {
        if is_fence(line) {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        if let Some(name) = line.strip_prefix("## ") {
            heads.push((i, name.trim_end()));
        } else if line.trim_end() == "##" {
            heads.push((i, ""));
        }
    }
    for (k, want) in SECTIONS.iter().enumerate() {
        match heads.get(k) {
            Some((_, got)) if got == want => {}
            Some((i, got)) => {
                return err(
                    i + 1,
                    if SECTIONS.contains(got) {
                        format!("the section `## {got}` is out of order; expected `## {want}`")
                    } else {
                        format!("unexpected section `## {got}`; expected `## {want}`")
                    },
                );
            }
            None => {
                return err(lines.len(), format!("the section `## {want}` is missing"));
            }
        }
    }
    if let Some((i, got)) = heads.get(SECTIONS.len()) {
        return err(
            i + 1,
            format!("unexpected section `## {got}` after `## Handoff`"),
        );
    }
    if fenced {
        return err(lines.len(), "a fenced code block is not closed");
    }
    if let Some(i) = (body_start..heads[0].0).find(|i| !lines[*i].trim().is_empty()) {
        return err(
            i + 1,
            "text between the frontmatter and `## Goal`; put it in a section",
        );
    }

    // Acceptance criteria: a checklist.
    let (ac, notes) = (heads[1].0, heads[2].0);
    let mut items = 0;
    for (i, l) in lines.iter().enumerate().take(notes).skip(ac + 1) {
        if l.starts_with("- [ ] ") || l.starts_with("- [x] ") || l.starts_with("- [X] ") {
            items += 1;
        } else if l.starts_with("- ") || l.starts_with("* ") || l.starts_with("+ ") {
            return err(
                i + 1,
                "acceptance criteria are a checklist: start each item with - [ ] or - [x]",
            );
        }
    }
    if items == 0 {
        return err(ac + 1, "the acceptance criteria have no checklist item");
    }

    // The description: Goal, Acceptance criteria and Notes, as in the file.
    let handoff_at = heads[3].0;
    let mut end = handoff_at;
    while end > heads[0].0 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    let mut description = lines[heads[0].0..end].join("\n");
    description.push('\n');
    if description.len() > MAX_TEXT {
        return err(
            heads[0].0 + 1,
            format!(
                "the description is {} bytes; at most {MAX_TEXT}",
                description.len()
            ),
        );
    }

    // The handoff.
    let mut hl: Vec<&str> = lines[handoff_at + 1..].to_vec();
    while hl.first().is_some_and(|l| l.trim().is_empty()) {
        hl.remove(0);
    }
    while hl.last().is_some_and(|l| l.trim().is_empty()) {
        hl.pop();
    }
    let handoff_text = hl.join("\n").trim_end().to_string();
    if handoff_text.len() > MAX_TEXT {
        return err(
            handoff_at + 1,
            format!(
                "the handoff is {} bytes; at most {MAX_TEXT}",
                handoff_text.len()
            ),
        );
    }
    let handoff = (!handoff_text.is_empty() && handoff_text != NOT_STARTED).then_some(handoff_text);

    Ok(TaskFile {
        id: id.to_string(),
        title,
        status: status.to_string(),
        milestone: milestone.to_string(),
        depends_on,
        created: values[5].to_string(),
        updated: values[6].to_string(),
        description,
        handoff,
        sha256,
    })
}

// ----- the engine operation -------------------------------------------------------------------

/// `matyan import` (cli.md section 6.24).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportRequest {
    /// The directory with the `T-*.md` files.
    pub dir: PathBuf,
    /// Print the plan; write nothing.
    pub dry_run: bool,
    /// Skip files that can't be imported instead of importing nothing.
    pub skip_invalid: bool,
    /// Task status -> project status (`--status-map`); identity for the others.
    pub status_map: BTreeMap<String, String>,
}

/// What happened to one file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImportedFile {
    /// The source path recorded in the `import` field.
    pub path: String,
    /// The task ID, `null` when the file didn't parse that far.
    pub alias: Option<String>,
    /// The ticket, `null` for a new ticket in a dry run and for invalid files.
    pub ticket: Option<String>,
    /// `created`, `updated`, `unchanged` or `skipped`.
    pub action: String,
    /// The fields written: `title`, `status`, `labels`, `deps`, `description`, `handoff`,
    /// `import` (all of them for a new ticket).
    pub changes: Vec<String>,
    /// Why a file was skipped.
    pub reason: Option<String>,
}

/// A file that can't be imported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InvalidTask {
    pub path: String,
    pub line: usize,
    pub message: String,
}

/// Counts by action.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ImportCounts {
    pub created: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub skipped: usize,
}

/// The result of an import: cli.md's `files` and `writes`, plus `invalid`, `warnings`,
/// `counts` and `dry_run`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImportResult {
    pub files: Vec<ImportedFile>,
    pub writes: Vec<WriteDto>,
    pub invalid: Vec<InvalidTask>,
    pub warnings: Vec<String>,
    pub counts: ImportCounts,
    pub dry_run: bool,
}

/// One file's plan.
struct FilePlan {
    path: String,
    alias: String,
    /// `None` for a file skipped before it had a ticket.
    ticket: Option<TicketId>,
    new: bool,
    action: &'static str,
    changes: Vec<String>,
    items: Vec<String>,
    ops: Vec<Op>,
    reason: Option<String>,
}

/// The source path of a file: relative to the manifest directory when inside it, with `/`.
fn source_path(manifest_dir: &Path, dir: &Path, file: &str) -> String {
    let rel = matyan_store::fsutil::canonicalize(dir).ok().and_then(|d| {
        let m = matyan_store::fsutil::canonicalize(manifest_dir).ok()?;
        d.strip_prefix(&m).ok().map(Path::to_path_buf)
    });
    let base = match rel {
        Some(r) => r
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/"),
        None => dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    };
    if base.is_empty() {
        file.to_string()
    } else {
        format!("{base}/{file}")
    }
}

/// The `T-*.md` files of a directory, sorted by name.
fn task_files(dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    let rd = std::fs::read_dir(dir).map_err(|e| {
        Error::arg(format!(
            "cannot read the task directory {}: {e}",
            dir.display()
        ))
    })?;
    let mut out = Vec::new();
    for entry in rd {
        let entry = entry.map_err(|e| crate::error::io_error("read", dir, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("T-")
            && name.ends_with(".md")
            && entry.file_type().map(|t| t.is_file()).unwrap_or(false)
        {
            out.push((name, entry.path()));
        }
    }
    out.sort();
    Ok(out)
}

/// The `import` field of a ticket, if it is an object.
fn import_field(state: &TicketState) -> Option<&serde_json::Map<String, Value>> {
    state.field("import").and_then(Value::as_object)
}

impl Engine {
    /// Imports the task files of `req.dir` (cli.md section 6.24). If a file can't be parsed or
    /// mapped (an unknown status, a human-only status for an agent, a duplicate ID), nothing is
    /// imported and the call fails with `E_ARG` listing each file and line, unless
    /// `skip_invalid`.
    pub fn import_tasks(&mut self, req: &ImportRequest) -> Result<ImportResult> {
        if !req.dir.is_dir() {
            return Err(Error::arg(format!(
                "{} is not a directory",
                req.dir.display()
            )));
        }
        for (from, to) in &req.status_map {
            if !matyan_core::ids::is_name(from) || !matyan_core::ids::is_name(to) {
                return Err(Error::arg(format!(
                    "--status-map {from}={to}: both sides must be status names"
                )));
            }
        }
        self.op(|e| {
            if req.dry_run {
                e.import_locked(req)
            } else {
                e.require_trusted()?;
                e.with_write_lock(|e| {
                    e.refresh_locked()?;
                    e.import_locked(req)
                })
            }
        })
    }

    fn import_locked(&mut self, req: &ImportRequest) -> Result<ImportResult> {
        let files = task_files(&req.dir)?;
        if files.is_empty() {
            return Err(Error::arg(format!(
                "no task files (T-*.md) in {}",
                req.dir.display()
            )));
        }
        let manifest_dir = self.locs.manifest_dir.clone();
        let mut invalid: Vec<InvalidTask> = Vec::new();
        let mut parsed: Vec<(String, TaskFile)> = Vec::new();
        for (name, path) in &files {
            let src = source_path(&manifest_dir, &req.dir, name);
            let text = match std::fs::read(path) {
                Ok(b) => match String::from_utf8(b) {
                    Ok(t) => t,
                    Err(_) => {
                        invalid.push(InvalidTask {
                            path: src,
                            line: 1,
                            message: "the file is not UTF-8".into(),
                        });
                        continue;
                    }
                },
                Err(e) => {
                    invalid.push(InvalidTask {
                        path: src,
                        line: 1,
                        message: format!("cannot read the file: {e}"),
                    });
                    continue;
                }
            };
            match parse_task(&text) {
                Ok(t) => parsed.push((src, t)),
                Err(pe) => invalid.push(InvalidTask {
                    path: src,
                    line: pe.line,
                    message: pe.message,
                }),
            }
        }
        // Duplicate IDs: the second file and later ones are invalid.
        let mut first_of: HashMap<String, String> = HashMap::new();
        parsed.retain(|(src, t)| match first_of.get(&t.id) {
            Some(other) => {
                invalid.push(InvalidTask {
                    path: src.clone(),
                    line: 2,
                    message: format!("the id {} is also used by {other}", t.id),
                });
                false
            }
            None => {
                first_of.insert(t.id.clone(), src.clone());
                true
            }
        });
        parsed.sort_by(|a, b| {
            task_number(&a.1.id)
                .cmp(&task_number(&b.1.id))
                .then(a.1.id.cmp(&b.1.id))
        });

        // Existing aliases: one pass over the tickets.
        let mut aliases: HashMap<String, Vec<TicketId>> = HashMap::new();
        for id in self.index.ticket_ids()? {
            if let Some(t) = self.index.get_ticket(&id)?
                && t.exists
            {
                for l in t.links() {
                    if let Some(a) = l.strip_prefix("alias:") {
                        aliases.entry(a.to_string()).or_default().push(id.clone());
                    }
                }
            }
        }

        // Match each file to a ticket, and draw IDs for the new ones first.
        enum Target {
            New(TicketId),
            Existing(TicketId),
            Skip(Option<TicketId>, String),
        }
        let project = self.index.get_project()?;
        let settings = ProjectSettings::from_project(&project);
        let agent = self.actor.kind == ActorKind::Agent;
        // With --skip-invalid, a file found unimportable while planning (an unknown or
        // human-only status) is dropped and the rest planned again, so no other file gets a
        // dependency on a ticket that is never created.
        let (plans, warnings) = loop {
            let mut planning_invalid: Vec<InvalidTask> = Vec::new();
            let prefix = self.prefix().to_string();
            let random = self.random.clone();
            let mut drawn: BTreeSet<TicketId> = BTreeSet::new();
            let mut targets: Vec<Target> = Vec::new();
            for (_, t) in &parsed {
                let target = match aliases.get(&t.id).map(Vec::as_slice) {
                    None | Some([]) => {
                        let index = &self.index;
                        let id = ids::new_ticket_id(&prefix, &random, |id| {
                            Ok(drawn.contains(id) || index.summary(id)?.is_some())
                        })?;
                        drawn.insert(id.clone());
                        Target::New(id)
                    }
                    Some([one]) => {
                        let deleted = self.index.get_ticket(one)?.is_some_and(|s| s.deleted());
                        if deleted {
                            Target::Skip(
                                Some(one.clone()),
                                format!("{one} is deleted in Matyan; left alone"),
                            )
                        } else {
                            Target::Existing(one.clone())
                        }
                    }
                    Some(many) => Target::Skip(
                        None,
                        format!(
                            "the alias {} names {} tickets ({}); left alone",
                            t.id,
                            many.len(),
                            many.iter()
                                .map(TicketId::as_str)
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    ),
                };
                targets.push(target);
            }
            // T-ID -> ticket, through the files of this run first, then the aliases.
            let mut by_alias: HashMap<String, TicketId> = HashMap::new();
            for ((_, t), target) in parsed.iter().zip(&targets) {
                match target {
                    Target::New(id) | Target::Existing(id) | Target::Skip(Some(id), _) => {
                        by_alias.insert(t.id.clone(), id.clone());
                    }
                    Target::Skip(None, _) => {}
                }
            }
            for (a, ts) in &aliases {
                if ts.len() == 1 {
                    by_alias.entry(a.clone()).or_insert_with(|| ts[0].clone());
                }
            }

            // Plan every file before writing anything (all or nothing).
            let mut warnings: Vec<String> = Vec::new();
            let mut plans: Vec<FilePlan> = Vec::new();
            for ((src, t), target) in parsed.iter().zip(targets) {
                let status = req
                    .status_map
                    .get(&t.status)
                    .cloned()
                    .unwrap_or_else(|| t.status.clone());
                if !settings.is_known_status(&status) {
                    planning_invalid.push(InvalidTask {
                        path: src.clone(),
                        line: 4,
                        message: format!(
                            "status {status} is not a status of this project ({}); map it with \
                             --status-map {}=<status>",
                            settings::status_names(&settings),
                            t.status
                        ),
                    });
                    continue;
                }
                let mut deps: Vec<TicketId> = Vec::new();
                for d in &t.depends_on {
                    match by_alias.get(d) {
                        Some(id) => deps.push(id.clone()),
                        None => warnings.push(format!(
                            "{} depends on {d}, which matches no file and no alias; skipped",
                            t.id
                        )),
                    }
                }
                let (id, new) = match target {
                    Target::New(id) => (id, true),
                    Target::Existing(id) => (id, false),
                    Target::Skip(id, reason) => {
                        warnings.push(format!("{}: {reason}", t.id));
                        plans.push(FilePlan {
                            path: src.clone(),
                            alias: t.id.clone(),
                            ticket: id,
                            new: false,
                            action: "skipped",
                            changes: Vec::new(),
                            items: Vec::new(),
                            ops: Vec::new(),
                            reason: Some(reason),
                        });
                        continue;
                    }
                };
                let import = json!({
                    "source": src,
                    "created": t.created,
                    "updated": t.updated,
                    "deps": t.depends_on,
                    "sha256": t.sha256,
                });
                let plan = if new {
                    plan_new(&id, t, &status, &deps, import)
                } else {
                    let state = self
                        .index
                        .get_ticket(&id)?
                        .ok_or_else(|| Error::internal(format!("{id} vanished")))?;
                    plan_existing(&state, t, &status, &deps, &by_alias, import)
                };
                let (action, changes, items, ops) = plan;
                let writes_status = ops
                    .iter()
                    .any(|o| matches!(o, Op::Set { field, .. } if field == "status"));
                if agent && writes_status && settings.is_human_only(&status) {
                    planning_invalid.push(InvalidTask {
                        path: src.clone(),
                        line: 4,
                        message: format!(
                            "only a human may set status {status} (human_only); run the import as \
                             the human"
                        ),
                    });
                    continue;
                }
                if let Err(e) = crate::write::check_values(&self.actor, &ops) {
                    planning_invalid.push(InvalidTask {
                        path: src.clone(),
                        line: 1,
                        message: e.message,
                    });
                    continue;
                }
                plans.push(FilePlan {
                    path: src.clone(),
                    alias: t.id.clone(),
                    ticket: Some(id),
                    new,
                    action,
                    changes,
                    items,
                    ops,
                    reason: None,
                });
            }
            if planning_invalid.is_empty() || !req.skip_invalid {
                invalid.extend(planning_invalid);
                break (plans, warnings);
            }
            let bad: BTreeSet<String> = planning_invalid.iter().map(|i| i.path.clone()).collect();
            parsed.retain(|(src, _)| !bad.contains(src));
            invalid.extend(planning_invalid);
        };
        invalid.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
        if !invalid.is_empty() && !req.skip_invalid {
            let mut msg = format!(
                "{} task file{} can't be imported; nothing was imported:",
                invalid.len(),
                if invalid.len() == 1 { "" } else { "s" }
            );
            for i in &invalid {
                msg.push_str(&format!("\n  {}:{}: {}", i.path, i.line, i.message));
            }
            return Err(Error::new(ErrorCode::Arg, msg)
                .with_hint("fix the files, or import the others with --skip-invalid"));
        }
        for w in &warnings {
            self.warn("import", None, w.clone());
        }

        // Write: one change per file, in T-ID order.
        let mut files_out: Vec<ImportedFile> = Vec::new();
        let mut writes = Vec::new();
        let mut counts = ImportCounts::default();
        for plan in plans {
            match plan.action {
                "created" => counts.created += 1,
                "updated" => counts.updated += 1,
                "unchanged" => counts.unchanged += 1,
                _ => counts.skipped += 1,
            }
            let shown_ticket = if req.dry_run && plan.new {
                None
            } else {
                plan.ticket.as_ref().map(TicketId::to_string)
            };
            if !req.dry_run
                && !plan.ops.is_empty()
                && let Some(tid) = &plan.ticket
            {
                let ops = plan.ops.clone();
                let c = self.commit(|p| {
                    p.ops = ops;
                    Ok(())
                })?;
                if let Some(change) = &c.change {
                    let rev = self
                        .index
                        .get_ticket(tid)?
                        .and_then(|s| s.updated)
                        .map(|h| h.to_string());
                    let ctx = self.read_ctx()?;
                    let mut new_conflicts = Vec::new();
                    for id in &c.new_conflicts {
                        if let Some(conf) = self.index.conflict(id)? {
                            new_conflicts.push(self.conflict_dto(&ctx, &conf)?);
                        }
                    }
                    writes.push(WriteDto {
                        change: Some(change.to_string()),
                        ticket: Some(tid.to_string()),
                        items: plan.items.clone(),
                        resolved: Vec::new(),
                        new_conflicts,
                        rev,
                        unchanged: Vec::new(),
                    });
                }
            }
            files_out.push(ImportedFile {
                path: plan.path,
                alias: Some(plan.alias),
                ticket: shown_ticket,
                action: plan.action.to_string(),
                changes: plan.changes,
                reason: plan.reason,
            });
        }
        for i in &invalid {
            counts.skipped += 1;
            let alias = i.path.rsplit('/').next().and_then(|n| {
                // `T-0003-slug.md` or `T-0003.md`.
                let n = n.strip_suffix(".md").unwrap_or(n);
                let id: String = n.split('-').take(2).collect::<Vec<_>>().join("-");
                is_task_id(&id).then_some(id)
            });
            files_out.push(ImportedFile {
                path: i.path.clone(),
                alias,
                ticket: None,
                action: "skipped".into(),
                changes: Vec::new(),
                reason: Some(format!("line {}: {}", i.line, i.message)),
            });
        }
        Ok(ImportResult {
            files: files_out,
            writes,
            invalid,
            warnings,
            counts,
            dry_run: req.dry_run,
        })
    }
}

type Planned = (&'static str, Vec<String>, Vec<String>, Vec<Op>);

/// A new ticket: every op of cli.md section 6.24 in one change.
fn plan_new(
    id: &TicketId,
    t: &TaskFile,
    status: &str,
    deps: &[TicketId],
    import: Value,
) -> Planned {
    let set = |field: &str, value: Value| Op::Set {
        ticket: id.clone(),
        field: field.into(),
        value,
    };
    let add = |field: &str, value: String| Op::Add {
        ticket: id.clone(),
        field: field.into(),
        value,
    };
    let mut ops = vec![
        Op::Create { ticket: id.clone() },
        set("title", Value::String(t.title.clone())),
        set("status", Value::String(status.to_string())),
        set("priority", Value::from(2)),
        set("type", Value::String("task".into())),
        add("labels", t.milestone_label()),
    ];
    for d in deps {
        ops.push(add("deps", d.to_string()));
    }
    ops.push(add("links", format!("alias:{}", t.id)));
    ops.push(Op::Desc {
        ticket: id.clone(),
        base: None,
        text: t.description.clone(),
    });
    let mut changes: Vec<String> = ["title", "status", "labels"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    if !deps.is_empty() {
        changes.push("deps".into());
    }
    changes.push("description".into());
    if let Some(h) = &t.handoff {
        ops.push(Op::Note {
            ticket: id.clone(),
            kind: "handoff".into(),
            body: h.clone(),
        });
        changes.push("handoff".into());
    }
    ops.push(set("import", import));
    changes.push("import".into());
    ("created", changes, vec!["created".into()], ops)
}

/// An existing ticket: only what differs from the file (the file wins).
fn plan_existing(
    s: &TicketState,
    t: &TaskFile,
    status: &str,
    deps: &[TicketId],
    by_alias: &HashMap<String, TicketId>,
    import: Value,
) -> Planned {
    let prev = import_field(s);
    if prev.and_then(|p| p.get("sha256")).and_then(Value::as_str) == Some(t.sha256.as_str()) {
        return ("unchanged", Vec::new(), Vec::new(), Vec::new());
    }
    let id = &s.id;
    let mut ops = Vec::new();
    let mut changes = Vec::new();
    let mut items = Vec::new();
    let set = |field: &str, value: Value| Op::Set {
        ticket: id.clone(),
        field: field.into(),
        value,
    };
    if s.title() != t.title {
        ops.push(set("title", Value::String(t.title.clone())));
        changes.push("title".to_string());
        items.push("title".to_string());
    }
    if s.status() != Some(status) {
        ops.push(set("status", Value::String(status.to_string())));
        changes.push("status".into());
        items.push(format!(
            "status {}->{}",
            item_value(s.field("status")),
            status
        ));
    }
    // The milestone label.
    let want = t.milestone_label();
    let mut added: Vec<String> = Vec::new();
    let mut removed: Vec<String> = Vec::new();
    if !s.labels().any(|l| l == want) {
        added.push(want.clone());
    }
    for l in s.labels() {
        if l.starts_with("milestone:") && l != want {
            removed.push(l.to_string());
        }
    }
    for a in &added {
        ops.push(Op::Add {
            ticket: id.clone(),
            field: "labels".into(),
            value: a.clone(),
        });
    }
    for r in &removed {
        ops.push(Op::Remove {
            ticket: id.clone(),
            field: "labels".into(),
            value: r.clone(),
        });
    }
    if let Some(i) = set_item(
        "labels",
        &added.iter().map(String::as_str).collect::<Vec<_>>(),
        &removed.iter().map(String::as_str).collect::<Vec<_>>(),
    ) {
        changes.push("labels".into());
        items.push(i);
    }
    // Deps: add what the file lists; remove what the previous import added and the file
    // no longer lists; leave deps added in Matyan alone.
    let current: BTreeSet<&str> = s.deps().collect();
    let mut dep_added: Vec<String> = Vec::new();
    let mut dep_removed: Vec<String> = Vec::new();
    for d in deps {
        if !current.contains(d.as_str()) && !dep_added.contains(&d.to_string()) {
            dep_added.push(d.to_string());
        }
    }
    let previous: Vec<&str> = prev
        .and_then(|p| p.get("deps"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    for old in previous {
        if t.depends_on.iter().any(|d| d == old) {
            continue;
        }
        if let Some(tid) = by_alias.get(old)
            && current.contains(tid.as_str())
            && !deps.contains(tid)
        {
            dep_removed.push(tid.to_string());
        }
    }
    for d in &dep_added {
        ops.push(Op::Add {
            ticket: id.clone(),
            field: "deps".into(),
            value: d.clone(),
        });
    }
    for d in &dep_removed {
        ops.push(Op::Remove {
            ticket: id.clone(),
            field: "deps".into(),
            value: d.clone(),
        });
    }
    if let Some(i) = set_item(
        "deps",
        &dep_added.iter().map(String::as_str).collect::<Vec<_>>(),
        &dep_removed.iter().map(String::as_str).collect::<Vec<_>>(),
    ) {
        changes.push("deps".into());
        items.push(i);
    }
    if s.description.text != t.description {
        ops.push(Op::Desc {
            ticket: id.clone(),
            base: s.description.head.clone(),
            text: t.description.clone(),
        });
        changes.push("description".into());
        items.push("description".into());
    }
    if let Some(h) = &t.handoff {
        let latest = s.notes.iter().rev().find(|n| n.kind == "handoff");
        if latest.map(|n| n.body.as_str()) != Some(h.as_str()) {
            ops.push(Op::Note {
                ticket: id.clone(),
                kind: "handoff".into(),
                body: h.clone(),
            });
            changes.push("handoff".into());
            items.push(format!("handoff {}", note_excerpt(h, 80)));
        }
    }
    ops.push(set("import", import));
    changes.push("import".into());
    items.push("import".into());
    ("updated", changes, items, ops)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "---\nid: T-0003\ntitle: Fold engine with per-field merge rules\nstatus: todo\nmilestone: M1\ndepends_on: [T-0001, T-0002]\ncreated: 2026-12-20\nupdated: 2026-12-21\n---\n## Goal\nWhat and why.\n\n## Acceptance criteria\n- [ ] One.\n- [x] Two.\n\n## Notes\nSome notes.\n\n## Handoff\nNot started.\n";

    #[test]
    fn parses_the_template() {
        let t = parse_task(GOOD).unwrap();
        assert_eq!(t.id, "T-0003");
        assert_eq!(t.title, "Fold engine with per-field merge rules");
        assert_eq!(t.depends_on, ["T-0001", "T-0002"]);
        assert_eq!(t.milestone_label(), "milestone:M1");
        assert_eq!(
            t.description,
            "## Goal\nWhat and why.\n\n## Acceptance criteria\n- [ ] One.\n- [x] Two.\n\n## Notes\nSome notes.\n"
        );
        assert_eq!(t.handoff, None);
        assert_eq!(t.sha256.len(), 64);
    }

    #[test]
    fn crlf_reads_as_lf() {
        let crlf = GOOD.replace('\n', "\r\n");
        let a = parse_task(GOOD).unwrap();
        let b = parse_task(&crlf).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn quoted_titles() {
        let f = GOOD.replace(
            "title: Fold engine with per-field merge rules",
            "title: \"Spec: the \\\"fold\\\" #1\"",
        );
        assert_eq!(parse_task(&f).unwrap().title, "Spec: the \"fold\" #1");
        let f = GOOD.replace(
            "title: Fold engine with per-field merge rules",
            "title: Spec: the fold",
        );
        let e = parse_task(&f).unwrap_err();
        assert_eq!(e.line, 3);
        assert!(e.message.contains("double quotes"), "{e:?}");
    }

    #[test]
    fn errors_name_the_line() {
        // (from, to, line, message); line 0: not checked.
        let cases: &[(&str, &str, usize, &str)] = &[
            (
                "status: todo\n",
                "",
                4,
                "the key `milestone` is out of order",
            ),
            (
                "depends_on: [T-0001, T-0002]",
                "depends_on: T-0001",
                6,
                "flow list",
            ),
            (
                "created: 2026-12-20",
                "created: 2026-13-01",
                7,
                "not a date",
            ),
            ("id: T-0003", "id: X-3", 2, "not a task ID"),
            (
                "## Notes\n",
                "## Remarks\n",
                17,
                "unexpected section `## Remarks`",
            ),
            ("- [ ] One.", "- One.", 14, "checklist"),
            (
                "## Handoff\nNot started.\n",
                "",
                0,
                "`## Handoff` is missing",
            ),
            (
                "---\n## Goal",
                "---\nstray\n## Goal",
                10,
                "between the frontmatter",
            ),
            (
                "[T-0001, T-0002]",
                "[T-0001, T-0003]",
                6,
                "depends on itself",
            ),
        ];
        for (from, to, line, msg) in cases {
            let f = GOOD.replacen(from, to, 1);
            let e = parse_task(&f).unwrap_err();
            assert!(e.message.contains(msg), "{from:?}: {e:?}");
            if *line != 0 {
                assert_eq!(e.line, *line, "{from:?}: {e:?}");
            }
        }
    }

    #[test]
    fn headings_in_code_fences_are_text() {
        let f = GOOD.replace("Some notes.\n", "```\n## Goal\n```\n");
        let t = parse_task(&f).unwrap();
        assert!(t.description.contains("```\n## Goal\n```\n"));
    }

    #[test]
    fn a_real_handoff_is_kept() {
        let f = GOOD.replace("Not started.\n", "\nDone: x.\nNext: y.\n\n");
        assert_eq!(
            parse_task(&f).unwrap().handoff.as_deref(),
            Some("Done: x.\nNext: y.")
        );
    }
}
