//! `matyan import` (cli.md section 6.24): the task files of `tasks/README.md` become tickets.

use std::collections::BTreeMap;
use std::path::PathBuf;

use clap::Args;
use matyan_engine::{Error, ImportRequest, Result};
use serde_json::json;

use crate::cmds::Ctx;
use crate::output::Output;

#[derive(Debug, Args)]
pub struct ImportArgs {
    /// The directory with the T-*.md files.
    // Its own arg ID: the ID `dir` is taken by the global `-C`.
    #[arg(id = "tasks_dir", value_name = "dir", default_value = "tasks")]
    pub dir: PathBuf,
    /// Show what would be written; write nothing.
    #[arg(long = "dry-run")]
    pub dry_run: bool,
    /// Skip files that can't be imported instead of importing nothing.
    #[arg(long = "skip-invalid")]
    pub skip_invalid: bool,
    /// Map task statuses to project statuses: <from>=<to>[,...]. Repeatable.
    #[arg(long = "status-map", value_name = "from=to[,...]")]
    pub status_map: Vec<String>,
}

/// `todo=open,done=closed` (repeatable) as a map.
pub fn parse_status_map(args: &[String]) -> Result<BTreeMap<String, String>> {
    let mut m = BTreeMap::new();
    for a in args {
        for pair in a.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let (from, to) = pair
                .split_once('=')
                .ok_or_else(|| Error::arg(format!("--status-map {pair:?}: write <from>=<to>")))?;
            m.insert(from.trim().to_string(), to.trim().to_string());
        }
    }
    Ok(m)
}

pub fn run(ctx: &mut Ctx, a: &ImportArgs) -> Result<Output> {
    let dir = if a.dir.is_absolute() {
        a.dir.clone()
    } else {
        let base = match &ctx.g.dir {
            Some(d) => d.clone(),
            None => std::env::current_dir()
                .map_err(|e| Error::internal(format!("cannot read the working directory: {e}")))?,
        };
        base.join(&a.dir)
    };
    let req = ImportRequest {
        dir,
        dry_run: a.dry_run,
        skip_invalid: a.skip_invalid,
        status_map: parse_status_map(&a.status_map)?,
    };
    let r = ctx.engine()?.import_tasks(&req)?;
    let mut h = String::new();
    let mut quiet = Vec::new();
    for f in &r.files {
        let what = match (f.action.as_str(), r.dry_run) {
            ("unchanged", _) => continue,
            ("created", false) => "created".to_string(),
            ("created", true) => "would create".to_string(),
            ("updated", dry) => format!(
                "{} ({})",
                if dry { "would update" } else { "updated" },
                f.changes.join(", ")
            ),
            (other, _) => format!(
                "{other}{}",
                f.reason
                    .as_deref()
                    .map(|r| format!(" ({r})"))
                    .unwrap_or_default()
            ),
        };
        let who = match (&f.alias, &f.ticket) {
            (Some(a), Some(t)) => format!("{a} -> {t}"),
            (Some(a), None) if f.action == "created" => format!("{a} -> new"),
            (Some(a), None) => a.clone(),
            (None, _) => f.path.clone(),
        };
        h.push_str(&format!("{who}  {what}\n"));
        if let Some(t) = &f.ticket {
            quiet.push(t.clone());
        }
    }
    let c = &r.counts;
    let n = r.files.len();
    let files = format!("{n} file{}", if n == 1 { "" } else { "s" });
    let skipped = if c.skipped > 0 {
        format!(", {} skipped", c.skipped)
    } else {
        String::new()
    };
    if r.dry_run {
        h.push_str(&format!(
            "dry run: {files}: {} to create, {} to update, {} unchanged{skipped}; nothing \
             written\n",
            c.created, c.updated, c.unchanged
        ));
    } else {
        h.push_str(&format!(
            "imported {files}: {} created, {} updated, {} unchanged{skipped}\n",
            c.created, c.updated, c.unchanged
        ));
    }
    Ok(Output::new(
        json!({"files": r.files, "writes": r.writes, "invalid": r.invalid,
               "warnings": r.warnings, "counts": r.counts, "dry_run": r.dry_run}),
        h,
    )
    .quiet(quiet.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_maps() {
        let m = parse_status_map(&["todo=open, done=closed".into(), "review=done".into()]).unwrap();
        assert_eq!(m.len(), 3);
        assert_eq!(m["todo"], "open");
        assert!(parse_status_map(&["todo".into()]).is_err());
    }
}
