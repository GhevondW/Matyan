//! The server's text for each example of mcp.md: the fixtures of `example_project.rs`, as the
//! engine's typed results, through the server's renderer (`matyan_mcp::format`, which writes
//! every engine line with `matyan_engine::compact`).

#![allow(dead_code)]

use matyan_engine::compact::{self, View};
use matyan_engine::read::GetResult;
use matyan_mcp::backend::{NextReply, SyncReport};
use matyan_mcp::format::{self, Reply};

use super::example_project as ex;
use super::to_engine as te;

pub fn view() -> View {
    View::new(ex::ME, ex::now())
}

/// The body of a reply.
pub fn body(r: &Reply) -> String {
    format::body(&view(), r).0
}

/// The server's text for the example called `name`.
pub fn render(name: &str) -> String {
    let now = ex::now();
    let v = view();
    match name {
        "stale" => format::error(&v, &te::error(&ex::stale(), now)).0,
        "next" => body(&Reply::Next(NextReply::List(te::next(&ex::next(), now)))),
        "next_claim" => body(&Reply::Next(NextReply::Claimed(Box::new(te::next_claim(
            &ex::next_claim(),
            now,
        ))))),
        "get" => body(&Reply::Get(GetResult::Ticket(Box::new(te::detail(
            &ex::get(),
            now,
        ))))),
        "get_conflict" => body(&Reply::Get(GetResult::Conflict(Box::new(te::conflict(
            &ex::get_conflict(),
        ))))),
        "search" => {
            let s = ex::search();
            body(&Reply::Search(
                te::search(&s, now),
                s.query.clone(),
                s.offset,
            ))
        }
        "claim" => body(&Reply::Claim(te::claim(&ex::claim(), now))),
        "error" => format::error(&v, &te::error(&ex::error(), now)).0,
        "release" => body(&Reply::Release(te::release(&ex::release(), now))),
        "create" => body(&Reply::Create(te::create(&ex::create(), now))),
        "update" => body(&Reply::Update(te::update(&ex::update()))),
        "update_desc" => body(&Reply::Update(te::update(&ex::update_desc()))),
        "comment" => body(&Reply::Comment(
            te::update(&super::view::UpdateOut {
                ticket: "mt-9a1cd".into(),
                ..Default::default()
            }),
            "worklog".into(),
        )),
        "handoff" => body(&Reply::Handoff(te::handoff(&ex::handoff(), now))),
        "resume" => body(&Reply::Resume(te::resume(
            &ex::resume(),
            ex::ME,
            Some("claude-opus-5-5"),
            now,
        ))),
        "ask_human" => body(&Reply::AskHuman(te::ask_result(&ex::ask_human()))),
        "sync" => body(&Reply::Sync(SyncReport::Synced {
            committed: 3,
            pushed: true,
            received: 7,
            received_tickets: 4,
            new_conflicts: ex::sync_conflicts().iter().map(te::conflict).collect(),
        })),
        "notices" => ex::notices()
            .iter()
            .map(|n| compact::notice_line(&v, &te::notice(n)))
            .collect::<Vec<_>>()
            .join("\n"),
        other => panic!("no renderer for example {other}"),
    }
}
