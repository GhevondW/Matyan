//! Code linking (brief section 4; cli.md section 6.23): a `Ticket: <id>` trailer in a code
//! commit links the commit to the ticket through a `commit:<sha>` link (format.md section 7).
//!
//! The scan reads the code repo's history with git's own trailer parsing
//! ([`matyan_git::Git::log_trailers`]), resolves each trailer value as a ticket ID (every
//! form of cli.md section 1, aliases included), and writes `add links commit:<full sha>` for
//! every ticket and commit not linked yet, up to [`MAX_OPS_PER_CHANGE`] ops per change. A
//! second scan writes nothing. The commit a scan stopped at is remembered per code work tree
//! in the state directory (`link-scan.json`), so the next scan reads only `<last>..HEAD`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use matyan_core::{Op, TicketId};
use matyan_git::{Git, GitError, LogRevs, ObjectId};
use serde::{Deserialize, Serialize};

use crate::dto::WriteDto;
use crate::error::{Error, ErrorCode, Result};
use crate::ids;
use crate::open::Engine;

/// The trailer key (brief section 4). Git matches it case-insensitively.
pub const TRAILER_KEY: &str = "Ticket";

/// At most this many ops in one change (cli.md section 6.23).
pub const MAX_OPS_PER_CHANGE: usize = 1000;

/// The state file that remembers where each work tree's last scan stopped.
const STATE_FILE: &str = "link-scan.json";

/// `matyan link scan` (cli.md section 6.23).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkScanRequest {
    /// The code repo (a work tree); default: the git work tree that contains the manifest.
    pub repo: Option<PathBuf>,
    /// A revision or range to scan instead of `<last>..HEAD`.
    pub rev: Option<String>,
    /// The full history of every ref except the data branch.
    pub all: bool,
    /// Report what would be linked; write nothing and remember nothing.
    pub dry_run: bool,
}

/// One commit linked to one ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LinkedCommit {
    pub ticket: String,
    pub commit: String,
}

/// A trailer value that names no ticket this scan can link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnknownTicket {
    pub value: String,
    pub commit: String,
    /// Why: `unknown ticket`, `ambiguous: ...`, `deleted`.
    pub reason: String,
}

/// The result of a scan. The JSON of cli.md section 6.23, plus `repo`, `range`, `tickets`,
/// `already_linked` and `dry_run`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LinkScanResult {
    /// The work tree scanned.
    pub repo: String,
    /// What was scanned: `HEAD`, `<last>..HEAD`, the `--rev`, or `--all`.
    pub range: String,
    /// Commits read.
    pub scanned: usize,
    /// Ticket IDs found in trailers (after splitting values at commas and whitespace).
    pub trailers: usize,
    /// New links, written (or, with `dry_run`, to be written).
    pub linked: Vec<LinkedCommit>,
    /// The number of distinct tickets in `linked`.
    pub tickets: usize,
    /// Trailers whose link already existed.
    pub already_linked: usize,
    pub unknown: Vec<UnknownTicket>,
    pub writes: Vec<WriteDto>,
    pub dry_run: bool,
}

/// `link-scan.json`: the last scanned commit per work tree (its canonical path).
#[derive(Debug, Default, Serialize, Deserialize)]
struct ScanState {
    #[serde(default)]
    last: BTreeMap<String, String>,
}

fn git_error(e: GitError, repo: &Path) -> Error {
    match e {
        GitError::NotARepository { .. } => Error::arg(format!(
            "{} is not inside a git work tree; give the code repo with --repo",
            repo.display()
        )),
        GitError::InvalidInput(m) => Error::arg(m),
        GitError::TooOld { .. } | GitError::UnknownVersion { .. } | GitError::Spawn { .. } => {
            Error::arg(format!("{e}; link scan needs git"))
        }
        other => Error::internal(format!("git: {other}")),
    }
}

/// Splits a trailer value at commas and whitespace (cli.md section 6.23).
pub fn split_trailer_value(value: &str) -> impl Iterator<Item = &str> {
    value
        .split(|c: char| c == ',' || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

impl Engine {
    /// The git handle: the project's (branch mode), else `MATYAN_GIT` or `git` on `PATH`.
    fn link_git(&self) -> Result<Git> {
        if let Some(b) = &self.git {
            return Ok(b.git.clone());
        }
        let exe = std::env::var_os("MATYAN_GIT")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("git"));
        Git::new(&exe).map_err(|e| git_error(e, &self.locs.manifest_dir))
    }

    fn scan_state_path(&self) -> PathBuf {
        self.locs.state_dir.join(STATE_FILE)
    }

    fn load_scan_state(&self) -> ScanState {
        std::fs::read(self.scan_state_path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn save_scan_state(&self, s: &ScanState) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(s)
            .map_err(|e| Error::internal(format!("link-scan.json: {e}")))?;
        std::fs::create_dir_all(&self.locs.state_dir)
            .map_err(|e| crate::error::io_error("create", &self.locs.state_dir, e))?;
        matyan_store::fsutil::write_atomic(&self.scan_state_path(), &bytes)?;
        Ok(())
    }

    /// Scans the code repo's commits for `Ticket:` trailers and links them (cli.md section
    /// 6.23). Unknown, ambiguous and deleted tickets are reported in `unknown` and as
    /// `unknown_ticket` warnings.
    pub fn link_scan(&mut self, req: &LinkScanRequest) -> Result<LinkScanResult> {
        if req.all && req.rev.is_some() {
            return Err(Error::arg("give --rev or --all, not both"));
        }
        self.op(|e| e.link_scan_inner(req))
    }

    fn link_scan_inner(&mut self, req: &LinkScanRequest) -> Result<LinkScanResult> {
        let git = self.link_git()?;
        let start = req
            .repo
            .clone()
            .unwrap_or_else(|| self.locs.manifest_dir.clone());
        let top = git
            .show_toplevel(&start)
            .map_err(|e| git_error(e, &start))?
            .ok_or_else(|| {
                Error::arg(format!(
                    "{} is not inside a git work tree; give the code repo with --repo",
                    start.display()
                ))
            })?;
        let top = matyan_store::fsutil::canonicalize(&top).unwrap_or(top);
        let key = top.to_string_lossy().into_owned();
        let head = git
            .resolve_commit(&top, "HEAD")
            .map_err(|e| git_error(e, &top))?;

        // The range (cli.md section 6.23).
        let mut state = self.load_scan_state();
        let (revs, range) = if req.all {
            let mut excluded = Vec::new();
            if let Some(b) = &self.git {
                excluded.push(format!("refs/heads/{}", b.branch));
                excluded.push(format!("refs/remotes/*/{}", b.branch));
            }
            (LogRevs::AllExcept(excluded), "--all".to_string())
        } else if let Some(r) = &req.rev {
            (LogRevs::Revs(vec![r.clone()]), r.clone())
        } else {
            match &head {
                None => (LogRevs::Revs(Vec::new()), "HEAD (no commits)".to_string()),
                Some(h) => {
                    let last = state
                        .last
                        .get(&key)
                        .and_then(|s| ObjectId::parse(s).ok())
                        .filter(|l| git.is_ancestor_in(&top, l, h).unwrap_or(false));
                    match last {
                        Some(l) => {
                            let r = format!("{l}..{h}");
                            (
                                LogRevs::Revs(vec![r]),
                                format!("{}..HEAD", short(l.as_str())),
                            )
                        }
                        None => (LogRevs::Revs(vec![h.to_string()]), "HEAD".to_string()),
                    }
                }
            }
        };
        let mut log =
            git.log_trailers(&top, TRAILER_KEY, &revs)
                .map_err(|e| match (e, &req.rev) {
                    // A range git can't read is the caller's mistake.
                    (GitError::Failed { stderr, .. }, Some(r)) => Error::arg(format!(
                        "git can't read the range {r}: {}",
                        stderr.lines().next().unwrap_or("").trim()
                    )),
                    (e, _) => git_error(e, &top),
                })?;
        log.reverse(); // oldest first, so links are added in history order

        // Resolve every trailer value once.
        let prefix = self.prefix().to_string();
        let mut resolved: HashMap<String, std::result::Result<TicketId, String>> = HashMap::new();
        let mut trailers = 0usize;
        let mut wanted: Vec<(TicketId, String)> = Vec::new();
        let mut unknown = Vec::new();
        let mut seen_pairs: BTreeSet<(String, String)> = BTreeSet::new();
        for c in &log {
            let sha = c.commit.to_string();
            for v in &c.values {
                for part in split_trailer_value(v) {
                    trailers += 1;
                    let r = resolved
                        .entry(part.to_string())
                        .or_insert_with(|| match ids::resolve_ticket(&self.index, &prefix, part) {
                            Ok(id) => match self.index.get_ticket(&id) {
                                Ok(Some(t)) if t.deleted() => Err("deleted".to_string()),
                                _ => Ok(id),
                            },
                            Err(err) if err.code == ErrorCode::Ambiguous => {
                                Err(format!("ambiguous: {}", err.message))
                            }
                            Err(_) => Err("unknown ticket".to_string()),
                        })
                        .clone();
                    match r {
                        Ok(id) => {
                            if seen_pairs.insert((id.to_string(), sha.clone())) {
                                wanted.push((id, sha.clone()));
                            }
                        }
                        Err(reason) => unknown.push(UnknownTicket {
                            value: part.to_string(),
                            commit: sha.clone(),
                            reason,
                        }),
                    }
                }
            }
        }
        for u in &unknown {
            let c = short(&u.commit);
            let message = match u.reason.as_str() {
                "unknown ticket" => format!("unknown ticket {} in commit {c}", u.value),
                "deleted" => format!("deleted ticket {} in commit {c}; not linked", u.value),
                other => format!("{} in commit {c} is {other}; not linked", u.value),
            };
            self.warn("unknown_ticket", Some(u.value.clone()), message);
        }

        // What isn't linked yet.
        let mut todo: Vec<(TicketId, String)> = Vec::new();
        let mut already = 0usize;
        let mut links_of: HashMap<TicketId, BTreeSet<String>> = HashMap::new();
        for (id, sha) in &wanted {
            let set = match links_of.get(id) {
                Some(s) => s,
                None => {
                    let s: BTreeSet<String> = self
                        .index
                        .get_ticket(id)?
                        .map(|t| t.links().map(str::to_string).collect())
                        .unwrap_or_default();
                    links_of.entry(id.clone()).or_insert(s)
                }
            };
            if set.contains(&format!("commit:{sha}")) {
                already += 1;
            } else {
                todo.push((id.clone(), sha.clone()));
            }
        }

        let mut writes = Vec::new();
        let mut linked = Vec::new();
        if req.dry_run {
            linked = todo
                .iter()
                .map(|(id, sha)| LinkedCommit {
                    ticket: id.to_string(),
                    commit: sha.clone(),
                })
                .collect();
        } else {
            for chunk in todo.chunks(MAX_OPS_PER_CHANGE) {
                let chunk = chunk.to_vec();
                let c = self.commit(|p| {
                    // Under the lock: skip what another process linked meanwhile.
                    let mut added = Vec::new();
                    for (id, sha) in &chunk {
                        let link = format!("commit:{sha}");
                        let present = p
                            .index
                            .get_ticket(id)?
                            .is_some_and(|t| t.links().any(|l| l == link));
                        if !present {
                            p.ops.push(Op::Add {
                                ticket: id.clone(),
                                field: "links".into(),
                                value: link,
                            });
                            added.push((id.clone(), sha.clone()));
                        }
                    }
                    crate::write::check_values(p.actor, &p.ops)?;
                    Ok(added)
                })?;
                let tickets: BTreeSet<&TicketId> = c.out.iter().map(|(t, _)| t).collect();
                if let Some(change) = &c.change {
                    let one = (tickets.len() == 1).then(|| tickets.iter().next().copied());
                    let ticket = one.flatten();
                    let rev = match ticket {
                        Some(t) => self
                            .index
                            .get_ticket(t)?
                            .and_then(|s| s.updated)
                            .map(|h| h.to_string()),
                        None => c.hlc.map(|h| h.to_string()),
                    };
                    let ctx = self.read_ctx()?;
                    let mut new_conflicts = Vec::new();
                    for id in &c.new_conflicts {
                        if let Some(conf) = self.index.conflict(id)? {
                            new_conflicts.push(self.conflict_dto(&ctx, &conf)?);
                        }
                    }
                    writes.push(WriteDto {
                        change: Some(change.to_string()),
                        ticket: ticket.map(|t| t.to_string()),
                        items: vec![format!(
                            "links +{} commit{}",
                            c.out.len(),
                            if c.out.len() == 1 { "" } else { "s" }
                        )],
                        resolved: Vec::new(),
                        new_conflicts,
                        rev,
                        unchanged: Vec::new(),
                    });
                }
                linked.extend(c.out.into_iter().map(|(id, sha)| LinkedCommit {
                    ticket: id.to_string(),
                    commit: sha,
                }));
            }
            // Remember where this scan stopped (not for an arbitrary --rev).
            if req.rev.is_none()
                && let Some(h) = &head
            {
                state.last.insert(key.clone(), h.to_string());
                self.save_scan_state(&state)?;
            }
        }
        let tickets = linked
            .iter()
            .map(|l| l.ticket.as_str())
            .collect::<BTreeSet<_>>()
            .len();
        Ok(LinkScanResult {
            repo: key,
            range,
            scanned: log.len(),
            trailers,
            linked,
            tickets,
            already_linked: already,
            unknown,
            writes,
            dry_run: req.dry_run,
        })
    }
}

/// The first 7 characters of a commit ID, as git shows it.
pub fn short(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailer_values_split_at_commas_and_whitespace() {
        let parts: Vec<&str> = split_trailer_value("mt-7f3k9, T-0003  mt-2b8xq,,").collect();
        assert_eq!(parts, ["mt-7f3k9", "T-0003", "mt-2b8xq"]);
        assert_eq!(split_trailer_value("  ").count(), 0);
    }
}
