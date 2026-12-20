//! The `matyan` binary.
//!
//! Spec: `docs/spec/cli.md`.

mod cli;
mod cmds;
mod cmds_sync;
mod human;
mod import;
mod link;
mod markers;
mod output;
mod session;

use clap::Parser;
use matyan_engine::{ActorEnv, ErrorCode};

use crate::cli::{Cli, FormatArg};
use crate::output::{Format, NoticeOut, print_err, print_ok};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cli = match Cli::try_parse_from(&args) {
        Ok(c) => c,
        Err(e) => {
            use clap::error::ErrorKind;
            let code = match e.kind() {
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => 0,
                _ => 2,
            };
            if code == 2 && wants_json(&args) {
                let msg = e.to_string();
                let first = msg.lines().next().unwrap_or("bad arguments").trim();
                let first = first.strip_prefix("error: ").unwrap_or(first);
                println!(
                    "{}",
                    serde_json::json!({"ok": false, "notices": [],
                        "error": {"code": "E_ARG", "message": first, "hint": "matyan help"}})
                );
                std::process::exit(2);
            }
            let _ = e.print();
            std::process::exit(code);
        }
    };
    if let cli::Command::Mcp(_) = &cli.command {
        std::process::exit(cmds::mcp(&cli.global));
    }
    let actor_env = ActorEnv::from_process();
    let format = match (cli.global.json, cli.global.compact, cli.global.format) {
        (true, _, _) => Format::Json,
        (_, true, _) => Format::Compact,
        (_, _, Some(FormatArg::Json)) => Format::Json,
        (_, _, Some(FormatArg::Compact)) => Format::Compact,
        (_, _, Some(FormatArg::Human)) => Format::Human,
        _ if actor_env.is_agent() => Format::Compact,
        _ => Format::Human,
    };
    let mut ctx = cmds::Ctx {
        g: cli.global.clone(),
        format,
        actor_env,
        engine: None,
        notices: Vec::new(),
        session: None,
        command: format!(
            "matyan {}",
            args.iter()
                .skip(1)
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(" ")
        ),
    };
    // Hints name CLI commands, not MCP calls (mt-jfzqf).
    let result = cmds::run(&mut ctx, &cli.command).map_err(output::cli_error);
    ctx.collect_notices();
    if let Err(e) = &result
        && e.code == ErrorCode::HumanOnly
        && ctx.agent()
    {
        ctx.notices.push(NoticeOut {
            kind: "agent_env".into(),
            subject: None,
            message: "the CLI writes as an agent because MATYAN_AGENT or CLAUDECODE=1 is set; \
                      make human-only changes from a separate terminal"
                .into(),
            line: None,
        });
    }
    notices(&mut ctx, &result);
    let code = match result {
        Ok(out) => {
            print_ok(ctx.format, ctx.g.quiet, &ctx.notices, &out);
            out.exit
        }
        Err(e) => {
            let compact = (ctx.format == Format::Compact)
                .then(|| {
                    ctx.engine.as_ref().map(|en| {
                        matyan_engine::compact::error(
                            &matyan_engine::compact::View::new(en.actor_id(), en.now_ms()),
                            &e,
                        )
                    })
                })
                .flatten();
            print_err(ctx.format, &ctx.notices, &e, compact)
        }
    };
    std::process::exit(code);
}

/// Whether a command line that clap refused asks for the JSON format, with the precedence of
/// `main` (`--json`, then `--compact`, then `--format`): its parse error must be JSON too (cli.md
/// section 1). `--format json` is two arguments as often as `--format=json` is one.
fn wants_json(args: &[String]) -> bool {
    let (mut json, mut compact, mut format) = (false, false, None);
    let mut it = args.iter().skip(1).map(String::as_str);
    while let Some(a) = it.next() {
        match a {
            "--" => break,
            "--json" => json = true,
            "--compact" => compact = true,
            "--format" => format = it.next(),
            _ => {
                if let Some(v) = a.strip_prefix("--format=") {
                    format = Some(v);
                }
            }
        }
    }
    json || (!compact && format == Some("json"))
}

/// The notices of this response (cli.md section 7, mcp.md section 4.5), as the MCP server
/// sends them: what the body showed counts as delivered; the session's event notices; in the
/// compact format also the state notices (once per session when they start or change), in the
/// order of mcp.md 4.5, at most 10, the rest held in the session file for the next command.
fn notices(ctx: &mut cmds::Ctx, result: &matyan_engine::Result<output::Output>) {
    let compact = ctx.format == Format::Compact;
    let Some(e) = ctx.engine.as_mut() else {
        return;
    };
    let view = matyan_engine::compact::View::new(e.actor_id(), e.now_ms());
    let shown = match result {
        Ok(out) => out.shown.clone(),
        Err(err) => {
            let mut s = matyan_engine::compact::Shown::default();
            s.error(&view, err);
            s
        }
    };
    // Blocked by invalid files (an E_INVALID_DATA refresh, or doctor): the index holds a partial
    // set of changes, and nothing folded from it is served (mcp.md 3.1), event notices included.
    // The session stays where it was, so those notices come once the data is valid again.
    let blocked = !e.blocked_files().is_empty();
    if let Some(s) = ctx.session.as_mut().filter(|_| !blocked) {
        s.record_delivered(shown.conflicts.iter().map(String::as_str));
        s.answered.extend(shown.answered.iter().cloned());
        let ns = session::notices(e, s);
        ctx.notices.extend(ns);
        if let Ok(out) = result {
            session::record(s, &e.actor_id(), &out.json);
            for (ticket, head) in &out.desc_bases {
                s.record_desc_base(ticket, head.as_deref());
            }
        }
        let _ = e.collect_notices(s);
    }
    if compact {
        let states = e.state_notices().unwrap_or_default();
        let mut pending: Vec<matyan_engine::HeldNotice> = match ctx.session.as_mut() {
            Some(s) => std::mem::take(&mut s.held),
            None => Vec::new(),
        };
        pending.extend(ctx.notices.iter().map(|n| matyan_engine::HeldNotice {
            kind: n.kind.clone(),
            line: output::notice_line(n),
            held: false,
        }));
        let lines = match ctx.session.as_mut() {
            Some(s) => {
                for kind in ["untrusted", "sync_refused"] {
                    if !states.iter().any(|n| n.kind == kind) {
                        s.state_ended(kind);
                    }
                }
                for n in &states {
                    if s.state_due(n) {
                        pending.push(matyan_engine::HeldNotice {
                            kind: n.kind.clone(),
                            line: n.line.clone(),
                            held: false,
                        });
                    }
                }
                let (lines, held) = matyan_engine::arrange_notices(pending);
                s.held = held;
                lines
            }
            // Without a session every command is a new session: its state notices, and
            // nothing to hold notices in.
            None => {
                pending.extend(states.into_iter().map(|n| matyan_engine::HeldNotice {
                    kind: n.kind,
                    line: n.line,
                    held: false,
                }));
                pending.sort_by_key(|n| matyan_engine::notice_rank(&n.kind));
                pending.into_iter().map(|n| n.line).collect()
            }
        };
        ctx.notices = lines
            .into_iter()
            .map(|line| NoticeOut {
                kind: String::new(),
                subject: None,
                message: line.trim_start_matches("! ").to_string(),
                line: Some(line),
            })
            .collect();
    }
    if let Some(s) = ctx.session.as_ref() {
        session::save(e, s);
    }
}

#[cfg(test)]
mod tests {
    use super::wants_json;

    fn args(s: &str) -> Vec<String> {
        std::iter::once("matyan")
            .chain(s.split_whitespace())
            .map(String::from)
            .collect()
    }

    #[test]
    fn parse_errors_are_json_in_every_spelling_of_the_json_format() {
        assert!(wants_json(&args("--json list --bogus")));
        assert!(wants_json(&args("list --bogus --format=json")));
        assert!(wants_json(&args("--format json list --bogus")));
        assert!(!wants_json(&args("--format human list --bogus")));
        assert!(!wants_json(&args("--compact --format json list")));
        assert!(!wants_json(&args("list --bogus")));
        assert!(!wants_json(&args("comment mt-1 -- --json")));
    }
}
