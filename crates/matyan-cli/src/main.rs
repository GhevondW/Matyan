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
            let wants_json = args.iter().any(|a| a == "--json" || a == "--format=json");
            if code == 2 && wants_json {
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
    let result = cmds::run(&mut ctx, &cli.command);
    ctx.collect_notices();
    // Event notices for an agent session, then what this command did (cli.md section 7).
    if let (Some(e), Some(s)) = (ctx.engine.as_mut(), ctx.session.as_mut()) {
        let ns = session::notices(e, s);
        ctx.notices.extend(ns);
        if let Ok(out) = &result {
            session::record(s, &e.actor_id(), &out.json);
        }
        let _ = e.collect_notices(s);
        session::save(e, s);
    }
    let code = match result {
        Ok(out) => {
            print_ok(ctx.format, ctx.g.quiet, &ctx.notices, &out);
            out.exit
        }
        Err(e) => {
            if e.code == ErrorCode::HumanOnly && ctx.agent() {
                ctx.notices.push(NoticeOut {
                    kind: "agent_env".into(),
                    subject: None,
                    message: "the CLI writes as an agent because MATYAN_AGENT or CLAUDECODE=1 \
                              is set; make human-only changes from a separate terminal"
                        .into(),
                    line: None,
                });
            }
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
