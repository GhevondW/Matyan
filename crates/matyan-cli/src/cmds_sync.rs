//! `matyan sync` and `matyan status` (cli.md sections 6.18 and 6.19).

use matyan_engine::compact::View;
use matyan_engine::{DoctorOptions, Engine, ErrorCode, Level, Result, SyncOptions};
use serde_json::json;

use crate::cli::{StatusArgs, SyncArgs};
use crate::cmds::Ctx;
use crate::output::{Format, Output};

/// `matyan sync [--no-push]`: the sync of runtime.md section 10. The report goes to stdout;
/// on `E_SYNC` and `E_REMOTE_INVALID` the human format still prints what was done.
pub fn sync(ctx: &mut Ctx, a: &SyncArgs) -> Result<Output> {
    let opts = SyncOptions {
        push: !a.no_push,
        ..SyncOptions::default()
    };
    let format = ctx.format;
    let e = ctx.engine()?;
    let view = View::new(e.actor_id(), e.now_ms());
    match e.sync(&opts) {
        Ok(r) => {
            let mut shown = matyan_engine::compact::Shown::default();
            shown.sync(&r);
            Ok(Output::new(json!({"sync": r}), r.human_text())
                .compact(r.compact_text(&view))
                .shown(shown))
        }
        Err(err) => {
            if format == Format::Human
                && let Some(r) = &err.sync
            {
                let text = r.human_text();
                if text.trim() != "nothing to commit; up to date" {
                    crate::output::print_stdout(&text);
                }
                if let Some(s) = &r.git_stderr {
                    for line in s.lines() {
                        crate::output::eprint_line(&format!("git: {line}"));
                    }
                }
            }
            Err(err)
        }
    }
}

/// `matyan status`. With invalid data, the first lines of the `doctor` report, then
/// `E_INVALID_DATA` (exit 6).
pub fn status(ctx: &mut Ctx, _a: &StatusArgs) -> Result<Output> {
    let report = match ctx.engine() {
        Ok(e) => e.status(),
        Err(err) => Err(err),
    };
    match report {
        Ok(r) => Ok(Output::new(json!({"status": r}), r.human_text())),
        Err(err) if err.code == ErrorCode::InvalidData => {
            if ctx.format == Format::Human {
                let mut opts = ctx.options(true)?;
                opts.allow_blocked = true;
                if let Ok(mut e) = Engine::open(opts)
                    && let Ok(d) = e.doctor(DoctorOptions::default())
                {
                    let mut lines = Vec::new();
                    for c in d.checks.iter().filter(|c| c.level == Level::Fail) {
                        lines.push(format!("FAIL  {:<10} {}", c.name, c.message));
                        for detail in c.details.iter().take(5) {
                            lines.push(format!("        {detail}"));
                        }
                    }
                    let mut text: Vec<&str> = lines.iter().take(12).map(String::as_str).collect();
                    text.push("Run `matyan doctor` for the full report.");
                    crate::output::print_stdout(&text.join("\n"));
                }
            }
            Err(err)
        }
        Err(err) => Err(err),
    }
}
