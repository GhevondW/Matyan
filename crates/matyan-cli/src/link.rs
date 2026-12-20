//! `matyan link scan` (cli.md section 6.23): link code commits to tickets through their
//! `Ticket:` trailers.

use std::path::PathBuf;

use clap::{Args, Subcommand};
use matyan_engine::Result;
use matyan_engine::links::{LinkScanRequest, short};
use serde_json::json;

use crate::cmds::Ctx;
use crate::output::Output;

#[derive(Debug, Args)]
pub struct LinkArgs {
    #[command(subcommand)]
    pub action: LinkAction,
}

#[derive(Debug, Subcommand)]
pub enum LinkAction {
    /// Link commits that carry a `Ticket: <id>` trailer to their tickets.
    Scan(LinkScanArgs),
}

#[derive(Debug, Args)]
pub struct LinkScanArgs {
    /// The code repo (default: the git work tree that contains the manifest).
    #[arg(long, value_name = "dir")]
    pub repo: Option<PathBuf>,
    /// A revision or range to scan (default: the commits since the last scan, else HEAD).
    #[arg(long, value_name = "range")]
    pub rev: Option<String>,
    /// Scan the full history of every ref (except the data branch).
    #[arg(long)]
    pub all: bool,
    /// Show what would be linked; write nothing.
    #[arg(long = "dry-run")]
    pub dry_run: bool,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

pub fn run(ctx: &mut Ctx, a: &LinkArgs) -> Result<Output> {
    let LinkAction::Scan(s) = &a.action;
    let req = LinkScanRequest {
        // Relative to `-C`, as every path argument (cli.md section 2).
        repo: s.repo.as_deref().map(|p| ctx.path_arg(p)).transpose()?,
        rev: s.rev.clone(),
        all: s.all,
        dry_run: s.dry_run,
    };
    let r = ctx.engine()?.link_scan(&req)?;
    let mut h = String::new();
    if r.dry_run {
        for l in &r.linked {
            h.push_str(&format!("would link {}  {}\n", l.ticket, short(&l.commit)));
        }
    }
    let new = plural(r.linked.len(), "new commit", "new commits");
    let to = plural(r.tickets, "ticket", "tickets");
    h.push_str(&format!(
        "{}scanned {}: {}; {} {new} to {to}\n",
        if r.dry_run { "dry run: " } else { "" },
        plural(r.scanned, "commit", "commits"),
        plural(r.trailers, "Ticket trailer", "Ticket trailers"),
        if r.dry_run { "would link" } else { "linked" },
    ));
    let mut ids: Vec<&str> = r.linked.iter().map(|l| l.ticket.as_str()).collect();
    ids.sort();
    ids.dedup();
    let quiet = ids.join("\n");
    Ok(Output::new(
        json!({"scanned": r.scanned, "trailers": r.trailers, "linked": r.linked,
               "unknown": r.unknown, "writes": r.writes, "repo": r.repo, "range": r.range,
               "tickets": r.tickets, "already_linked": r.already_linked,
               "dry_run": r.dry_run}),
        h,
    )
    .quiet(quiet))
}
