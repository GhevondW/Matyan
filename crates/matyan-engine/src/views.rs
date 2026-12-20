//! Generated Markdown views (format.md section 12, runtime.md section 15): one
//! `<ticket-id>.md` per ticket that is not deleted, and `INDEX.md`, in
//! `<manifest dir>/.matyan/views/`, never committed.
//!
//! `.generated.json` records, per view, the SHA-256 of the file as generated (and the previous
//! one), its size and mtime, the description head, and the generated value of every editable
//! field, so a hand edit is the difference between the file and those values
//! ([`crate::viewedit`]). A view whose hash matches neither recorded hash holds an edit that
//! hasn't been ingested yet and is never overwritten.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use matyan_core::canonical::sha256_hex;
use matyan_core::{TicketId, TicketState};
use matyan_index::Index;
use matyan_store::Lock;
use matyan_store::fsutil::format_utc;
use matyan_store::lock::LockOptions;
use serde::{Deserialize, Serialize};

use crate::error::{Result, io_error};
use crate::open::Engine;

/// The record file's name.
pub const GENERATED_FILE: &str = ".generated.json";
/// The index view's name.
pub const INDEX_FILE: &str = "INDEX.md";

/// The editable values of a view as generated.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewValues {
    pub title: String,
    pub status: Option<String>,
    pub priority: Option<i64>,
    pub assignee: Option<String>,
    #[serde(rename = "type")]
    pub ticket_type: Option<String>,
    pub labels: Vec<String>,
    pub deps: Vec<String>,
    pub links: Vec<String>,
    pub description: String,
}

/// The read-only parts of a view as generated.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadOnlyParts {
    pub id: String,
    pub claim: String,
    pub updated: String,
    /// SHA-256 of the notes section.
    pub notes: String,
}

/// One view's record in `.generated.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewRecord {
    pub hash: String,
    pub prev: Option<String>,
    pub size: u64,
    pub mtime_ns: i64,
    pub head: Option<String>,
    pub values: ViewValues,
    pub ro: ReadOnlyParts,
}

/// `.generated.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Generated {
    pub version: u32,
    pub epoch: String,
    pub seq: u64,
    pub views: BTreeMap<String, ViewRecord>,
}

impl Generated {
    pub(crate) fn load(dir: &Path) -> Generated {
        std::fs::read(dir.join(GENERATED_FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub(crate) fn save(&self, dir: &Path) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| crate::error::Error::internal(format!("views record: {e}")))?;
        write_view_file(&dir.join(GENERATED_FILE), &bytes)
    }
}

/// What `matyan views regen` did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ViewsReport {
    pub path: String,
    /// Views that exist now.
    pub tickets: usize,
    /// Views written (new or changed bytes).
    pub written: usize,
    /// Views removed (deleted tickets).
    pub removed: usize,
    /// Views left alone because they hold an edit not yet ingested.
    pub skipped: Vec<String>,
}

/// A temp file, then a rename. Views are disposable, so there is no fsync. If the write or the
/// rename fails (on Windows, for example, while another program has the view open without
/// `FILE_SHARE_DELETE`), the temp file is removed again.
pub(crate) fn write_view_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.tmp"));
    let mut f = std::fs::File::create(&tmp).map_err(|e| io_error("create", &tmp, e))?;
    let written = f.write_all(bytes).map_err(|e| io_error("write", &tmp, e));
    drop(f);
    let result =
        written.and_then(|()| std::fs::rename(&tmp, path).map_err(|e| io_error("rename", path, e)));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Size and mtime (ns) of a file.
pub(crate) fn stat(path: &Path) -> Option<(u64, i64)> {
    let m = std::fs::metadata(path).ok()?;
    let mtime = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0);
    Some((m.len(), mtime))
}

// ----- the frontmatter grammar --------------------------------------------------------------

/// Whether a scalar must be written as a JSON string to read back exactly.
fn needs_quote(s: &str, in_list: bool) -> bool {
    if s.is_empty() || s.trim() != s {
        return true;
    }
    let lower = s.to_ascii_lowercase();
    if ["null", "true", "false", "~", "yes", "no"].contains(&lower.as_str()) {
        return true;
    }
    if s.parse::<f64>().is_ok() {
        return true;
    }
    let first = s.chars().next().unwrap_or(' ');
    if "[]{}\"'-#&*!|>%@`,?:".contains(first) {
        return true;
    }
    if s.contains(": ") || s.contains(" #") || s.contains('"') || s.contains('\\') {
        return true;
    }
    if s.chars().any(char::is_control) {
        return true;
    }
    in_list && (s.contains(',') || s.contains('[') || s.contains(']'))
}

fn scalar(s: &str) -> String {
    if needs_quote(s, false) {
        serde_json::to_string(s).unwrap_or_default()
    } else {
        s.to_string()
    }
}

fn opt_scalar(s: Option<&str>) -> String {
    match s {
        None => "null".into(),
        Some(s) => scalar(s),
    }
}

fn list(items: &[String]) -> String {
    let parts: Vec<String> = items
        .iter()
        .map(|i| {
            if needs_quote(i, true) {
                serde_json::to_string(i).unwrap_or_default()
            } else {
                i.clone()
            }
        })
        .collect();
    format!("[{}]", parts.join(", "))
}

/// Parses a scalar back: `null`, a JSON string, or the bare text.
pub(crate) fn parse_scalar(raw: &str) -> std::result::Result<Option<String>, String> {
    let raw = raw.trim();
    if raw == "null" || raw == "~" || raw.is_empty() {
        return Ok(None);
    }
    if raw.starts_with('"') {
        return serde_json::from_str::<String>(raw)
            .map(Some)
            .map_err(|e| format!("bad quoted value {raw}: {e}"));
    }
    if let Some(inner) = raw.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')) {
        return Ok(Some(inner.replace("''", "'")));
    }
    Ok(Some(raw.to_string()))
}

/// Parses a flow list back: `[a, "b c", d]`.
pub(crate) fn parse_list(raw: &str) -> std::result::Result<Vec<String>, String> {
    let raw = raw.trim();
    if raw == "null" || raw.is_empty() {
        return Ok(Vec::new());
    }
    let inner = raw
        .strip_prefix('[')
        .and_then(|r| r.strip_suffix(']'))
        .ok_or_else(|| format!("{raw} is not a list like [a, b]"))?;
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_str = false;
    let mut escape = false;
    for c in inner.chars() {
        if in_str {
            cur.push(c);
            if escape {
                escape = false;
            } else if c == '\\' {
                escape = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                cur.push(c);
            }
            ',' => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    if in_str {
        return Err(format!("unterminated string in {raw}"));
    }
    out.push(cur);
    out.into_iter()
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .map(|item| parse_scalar(&item).map(|v| v.unwrap_or_default()))
        .collect()
}

// ----- rendering -----------------------------------------------------------------------------

/// The values a view shows for a ticket.
pub(crate) fn view_values(state: &TicketState) -> ViewValues {
    ViewValues {
        title: state.title().to_string(),
        status: state.status().map(str::to_string),
        priority: state.priority_value(),
        assignee: state.assignee().map(str::to_string),
        ticket_type: state.ticket_type().map(str::to_string),
        labels: state.labels().map(str::to_string).collect(),
        deps: state.deps().map(str::to_string).collect(),
        links: state.links().map(str::to_string).collect(),
        description: state.description.text.clone(),
    }
}

/// The claim line's value.
fn claim_text(state: &TicketState, until_ms: Option<u64>, active: bool) -> String {
    match (&state.claim, until_ms) {
        (Some(c), Some(until)) => {
            let t = format_utc(until);
            let t = format!("{}Z", &t[..19]);
            if active {
                format!("{} until {t}", c.holder)
            } else {
                format!("{} (expired {t})", c.holder)
            }
        }
        _ => "null".into(),
    }
}

/// The notes section (read-only). Every line of a note's body is indented by four spaces, so
/// no note line can be read as a heading: the only lines of a view that start with `## ` are
/// the section headings and the description's own, and the description ends at the last
/// `## Notes` line (format.md section 12).
fn notes_section(state: &TicketState) -> String {
    let mut out = String::new();
    for (i, n) in state.notes.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&format!(
            "### {} {} {}\n",
            format_utc(n.hlc.wall_ms),
            n.actor,
            n.kind
        ));
        for line in n.body.lines() {
            if !line.is_empty() {
                out.push_str("    ");
                out.push_str(line);
            }
            out.push('\n');
        }
    }
    out
}

/// A rendered view and its record (without stat values).
pub(crate) struct Rendered {
    pub bytes: Vec<u8>,
    pub record: ViewRecord,
}

/// Renders one ticket's view (format.md section 12).
pub(crate) fn render(state: &TicketState, until_ms: Option<u64>, active: bool) -> Rendered {
    let v = view_values(state);
    let claim = claim_text(state, until_ms, active);
    let updated = state.updated.map(|h| h.to_string()).unwrap_or_default();
    let notes = notes_section(state);
    let mut s = String::new();
    s.push_str("---\n");
    s.push_str(&format!("id: {}\n", state.id));
    s.push_str(&format!("title: {}\n", scalar(&v.title)));
    s.push_str(&format!("status: {}\n", opt_scalar(v.status.as_deref())));
    s.push_str(&format!(
        "priority: {}\n",
        v.priority.map_or("null".to_string(), |p| p.to_string())
    ));
    s.push_str(&format!(
        "assignee: {}\n",
        opt_scalar(v.assignee.as_deref())
    ));
    s.push_str(&format!("type: {}\n", opt_scalar(v.ticket_type.as_deref())));
    s.push_str(&format!("labels: {}\n", list(&v.labels)));
    s.push_str(&format!("deps: {}\n", list(&v.deps)));
    s.push_str(&format!("links: {}\n", list(&v.links)));
    s.push_str(&format!("claim: {claim}\n"));
    s.push_str(&format!("updated: {updated}\n"));
    s.push_str("---\n");
    s.push_str("## Description\n");
    s.push_str(&v.description);
    if !v.description.is_empty() && !v.description.ends_with('\n') {
        s.push('\n');
    }
    s.push_str("\n## Notes\n");
    s.push_str(&notes);
    let bytes = s.into_bytes();
    let record = ViewRecord {
        hash: sha256_hex(&bytes),
        prev: None,
        size: bytes.len() as u64,
        mtime_ns: 0,
        head: state.description.head.as_ref().map(|h| h.to_string()),
        values: v,
        ro: ReadOnlyParts {
            id: state.id.to_string(),
            claim,
            updated,
            notes: sha256_hex(notes.as_bytes()),
        },
    };
    Rendered { bytes, record }
}

/// A view parsed back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedView {
    pub values: ViewValues,
    pub ro: ReadOnlyParts,
    /// Frontmatter keys this grammar doesn't know.
    pub unknown_keys: Vec<String>,
}

/// Parses a view; the error says why it can't be read.
pub(crate) fn parse(text: &str) -> std::result::Result<ParsedView, String> {
    // Some editors save UTF-8 with a byte-order mark; it is not part of the view.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let text = text.replace("\r\n", "\n");
    let rest = text
        .strip_prefix("---\n")
        .ok_or("it must start with a `---` line")?;
    let end = rest
        .find("\n---\n")
        .map(|i| (i, i + 5))
        .or_else(|| rest.strip_suffix("\n---").map(|r| (r.len(), rest.len())))
        .ok_or("the frontmatter has no closing `---` line")?;
    let (front, body) = (&rest[..end.0], &rest[end.1..]);
    let mut values = ViewValues::default();
    let mut ro = ReadOnlyParts::default();
    let mut unknown = Vec::new();
    let mut seen_title = false;
    for line in front.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| format!("line {line:?} is not `key: value`"))?;
        match key.trim() {
            "id" => ro.id = value.trim().to_string(),
            "title" => {
                values.title = parse_scalar(value)?.unwrap_or_default();
                seen_title = true;
            }
            "status" => values.status = parse_scalar(value)?,
            "priority" => {
                values.priority = match parse_scalar(value)? {
                    None => None,
                    Some(p) => Some(
                        p.parse::<i64>()
                            .map_err(|_| format!("priority {p:?} is not a number"))?,
                    ),
                }
            }
            "assignee" => values.assignee = parse_scalar(value)?,
            "type" => values.ticket_type = parse_scalar(value)?,
            "labels" => values.labels = parse_list(value)?,
            "deps" => values.deps = parse_list(value)?,
            "links" => values.links = parse_list(value)?,
            "claim" => ro.claim = value.trim().to_string(),
            "updated" => ro.updated = value.trim().to_string(),
            other => unknown.push(other.to_string()),
        }
    }
    if !seen_title {
        return Err("the frontmatter has no `title`".into());
    }
    let body = body
        .strip_prefix("## Description\n")
        .or_else(|| body.strip_prefix("## Description"))
        .ok_or("the `## Description` heading must follow the frontmatter")?;
    let (desc, notes) = match body.rfind("\n## Notes\n") {
        Some(i) => (&body[..i], &body[i + "\n## Notes\n".len()..]),
        None => match body.strip_suffix("\n## Notes") {
            Some(d) => (&body[..d.len()], ""),
            None if body.starts_with("## Notes\n") => ("", &body["## Notes\n".len()..]),
            None => (body, ""),
        },
    };
    values.description = desc.to_string();
    ro.notes = sha256_hex(notes.as_bytes());
    Ok(ParsedView {
        values,
        ro,
        unknown_keys: unknown,
    })
}

/// Descriptions compared without the trailing line feeds the layout adds, and with CRLF read as
/// LF: [`parse`] reads the whole view that way, so a stored description with CRLF line ends
/// would otherwise always differ from its parsed view and be rewritten by an unrelated edit.
pub(crate) fn same_description(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.replace("\r\n", "\n");
    norm(a).trim_end_matches('\n') == norm(b).trim_end_matches('\n')
}

type IndexRow = (String, String, String, String, String);

/// `INDEX.md`: every ticket that is not deleted.
fn render_index(project: &str, rows: &[IndexRow]) -> Vec<u8> {
    let mut s = format!("# {project}: tickets\n\n");
    s.push_str("| ID | Title | Status | P | Claim |\n|---|---|---|---|---|\n");
    let esc = |t: &str| t.replace('|', "\\|");
    for (id, title, status, prio, claim) in rows {
        s.push_str(&format!(
            "| [{id}]({id}.md) | {} | {} | {} | {} |\n",
            esc(title),
            esc(status),
            prio,
            esc(claim)
        ));
    }
    s.into_bytes()
}

// ----- regeneration ---------------------------------------------------------------------------

pub(crate) fn view_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.md"))
}

/// Whether a generated view or `INDEX.md` was deleted since the last generation. A long-lived
/// process (MCP server, TUI) whose `seq` didn't move still regenerates it, as a deleted view is
/// regenerated (and "delete it to regenerate" is how an unparsable view is fixed).
fn views_missing(dir: &Path) -> bool {
    let generated = Generated::load(dir);
    !dir.join(INDEX_FILE).exists()
        || generated
            .views
            .keys()
            .any(|id| !view_path(dir, id).exists())
}

impl Engine {
    /// The views directory of this worktree.
    pub fn views_dir(&self) -> &Path {
        &self.locs.views_dir
    }

    /// `matyan views regen`: ingests hand edits, then regenerates every view and `INDEX.md`.
    pub fn regenerate_all_views(&mut self) -> Result<ViewsReport> {
        self.op(|e| {
            e.ingest_view_edits();
            e.regenerate_views(true)
        })
    }

    /// Regenerates the views of tickets whose `seq` moved since the last generation (all of
    /// them after a new epoch or with `full`), plus `INDEX.md`. Skips the round if another
    /// process holds `views.lock`.
    pub(crate) fn regenerate_views(&mut self, full: bool) -> Result<ViewsReport> {
        let dir = self.locs.views_dir.clone();
        let mut report = ViewsReport {
            path: dir.to_string_lossy().into_owned(),
            ..ViewsReport::default()
        };
        let version = self.index.version()?;
        if !full
            && self.views_seq.as_ref() == Some(&(version.epoch.clone(), version.seq))
            && !views_missing(&dir)
        {
            return Ok(report);
        }
        std::fs::create_dir_all(&dir).map_err(|e| io_error("create", &dir, e))?;
        let Some(_lock) = Lock::try_acquire(
            &self.locs.views_lock_path(),
            &LockOptions::with_timeout(std::time::Duration::ZERO),
        )?
        else {
            return Ok(report);
        };
        let mut generated = Generated::load(&dir);
        let all = full || generated.epoch != version.epoch || generated.version != 1;
        let ids: Vec<TicketId> = if all {
            self.index.ticket_ids()?
        } else {
            let mut ids = self.index.tickets_changed_since(generated.seq)?;
            // Views that disappeared are regenerated.
            for id in generated.views.keys() {
                if !view_path(&dir, id).exists()
                    && let Ok(t) = TicketId::parse(id)
                    && !ids.contains(&t)
                {
                    ids.push(t);
                }
            }
            ids
        };
        let now = self.clock.now_ms();
        let rule = self.lease_rule;
        let mut pending = Vec::new();
        for id in &ids {
            regenerate_one(
                &self.index,
                &dir,
                id,
                now,
                rule,
                &mut generated,
                &mut report,
                &mut pending,
            )?;
        }
        write_pending(&dir, &mut generated, pending)?;
        if all {
            // Records of tickets that no longer exist.
            let known: std::collections::BTreeSet<String> =
                ids.iter().map(|t| t.to_string()).collect();
            let gone: Vec<String> = generated
                .views
                .keys()
                .filter(|k| !known.contains(*k))
                .cloned()
                .collect();
            for g in gone {
                generated.views.remove(&g);
                let _ = std::fs::remove_file(view_path(&dir, &g));
            }
        }
        let mut rows = Vec::new();
        for s in self.index.list(&matyan_index::ListQuery {
            sort: matyan_index::Sort::Id,
            ..Default::default()
        })? {
            let claim = s
                .claimed_by_at(now, rule)
                .map(str::to_string)
                .unwrap_or_default();
            rows.push((
                s.id.to_string(),
                s.title.clone(),
                s.status.clone().unwrap_or_default(),
                s.priority.to_string(),
                claim,
            ));
        }
        let index_bytes = render_index(&self.locs.project, &rows);
        let index_path = dir.join(INDEX_FILE);
        if std::fs::read(&index_path).ok().as_deref() != Some(&index_bytes[..]) {
            write_view_file(&index_path, &index_bytes)?;
        }
        report.tickets = generated.views.len();
        generated.version = 1;
        generated.epoch = version.epoch.clone();
        generated.seq = version.seq;
        generated.save(&dir)?;
        self.views_seq = Some((version.epoch, version.seq));
        Ok(report)
    }
}

/// A rendered view to write once its record is saved ([`write_pending`]).
pub(crate) struct PendingView {
    key: String,
    path: PathBuf,
    bytes: Vec<u8>,
}

/// Renders one ticket's view into `generated` (and `pending`, if its bytes change). The view is
/// not written yet: [`write_pending`] saves the records first (runtime.md section 15,
/// atomicity), so a failure or crash between the two never leaves a view that matches neither
/// recorded hash, which the next operation would ingest as a hand edit.
#[allow(clippy::too_many_arguments)]
pub(crate) fn regenerate_one(
    index: &Index,
    dir: &Path,
    id: &TicketId,
    now: u64,
    rule: matyan_index::LeaseRule,
    generated: &mut Generated,
    report: &mut ViewsReport,
    pending: &mut Vec<PendingView>,
) -> Result<()> {
    let key = id.to_string();
    let path = view_path(dir, &key);
    let existing = std::fs::read(&path).ok();
    let existing_hash = existing.as_deref().map(sha256_hex);
    let record = generated.views.get(&key).cloned();
    // A view holding an edit that wasn't ingested is never overwritten.
    if let (Some(h), Some(r)) = (&existing_hash, &record)
        && h != &r.hash
        && Some(h) != r.prev.as_ref()
    {
        report.skipped.push(key);
        return Ok(());
    }
    let state = index.get_ticket(id)?;
    let Some(state) = state.filter(|s| s.exists && !s.deleted()) else {
        if existing.is_some() {
            let _ = std::fs::remove_file(&path);
            report.removed += 1;
        }
        generated.views.remove(&key);
        return Ok(());
    };
    let summary = index.summary(id)?;
    let claim = summary.as_ref().and_then(|s| s.claim.as_ref());
    let until = claim.map(|c| c.until_ms(rule));
    let active = claim.is_some_and(|c| c.is_active(now, rule));
    let rendered = render(&state, until, active);
    let mut rec = rendered.record;
    if existing.as_deref() != Some(&rendered.bytes[..]) {
        // Until the view is replaced, the file on disk is the previous generation.
        rec.prev = existing_hash.or_else(|| record.map(|r| r.hash));
        report.written += 1;
        pending.push(PendingView {
            key: key.clone(),
            path,
            bytes: rendered.bytes,
        });
    } else {
        rec.prev = record.and_then(|r| r.prev);
        if let Some((size, mtime)) = stat(&path) {
            rec.size = size;
            rec.mtime_ns = mtime;
        }
    }
    generated.views.insert(key, rec);
    Ok(())
}

/// Saves the records (each with the new hash and the one on disk), then writes the pending
/// views and records their size and mtime in `generated`; the caller saves it again.
pub(crate) fn write_pending(
    dir: &Path,
    generated: &mut Generated,
    pending: Vec<PendingView>,
) -> Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    generated.save(dir)?;
    for p in pending {
        write_view_file(&p.path, &p.bytes)?;
        if let (Some(r), Some((size, mtime))) = (generated.views.get_mut(&p.key), stat(&p.path)) {
            r.size = size;
            r.mtime_ns = mtime;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalars_and_lists_round_trip() {
        for s in [
            "plain",
            "with: colon",
            "#hash",
            "\"quoted\"",
            " lead",
            "null",
            "42",
            "- dash",
            "a # b",
            "[x]",
            "ünïcode",
        ] {
            assert_eq!(parse_scalar(&scalar(s)).unwrap().as_deref(), Some(s), "{s}");
        }
        let items: Vec<String> = ["a", "b,c", "d e", "x]y", "discovered_from:mt-1234"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(parse_list(&list(&items)).unwrap(), items);
        assert_eq!(parse_list("[]").unwrap(), Vec::<String>::new());
    }

    #[test]
    fn a_crlf_description_reads_back_as_the_same() {
        let stored = "line one\r\nline two\r\n";
        let mut state = TicketState::new(TicketId::parse("mt-7f3k9").unwrap());
        state.description.text = stored.to_string();
        let r = render(&state, None, false);
        let parsed = parse(&String::from_utf8(r.bytes).unwrap()).unwrap();
        assert!(same_description(&parsed.values.description, stored));
        assert!(!same_description("line one\nline 2\n", stored));
    }

    #[test]
    fn a_view_saved_with_a_byte_order_mark_parses() {
        let mut state = TicketState::new(TicketId::parse("mt-7f3k9").unwrap());
        state.description.text = "Body\n".into();
        let text = String::from_utf8(render(&state, None, false).bytes).unwrap();
        let plain = parse(&text).unwrap();
        assert_eq!(parse(&format!("\u{feff}{text}")).unwrap(), plain);
    }
}
