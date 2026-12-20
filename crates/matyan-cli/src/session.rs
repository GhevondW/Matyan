//! The session file of a CLI agent with `MATYAN_SESSION` (cli.md section 7, runtime.md
//! section 2): `<state dir>/sessions/<first 12 hex of SHA-256 of the actor ID>.json`, holding
//! what the MCP server keeps in memory: claimed and touched tickets, asks, description bases,
//! delivered notices, the recorded model. Event notices and description bases then work across
//! invocations. Without a session, only state notices are shown and the base is the head.

use std::path::PathBuf;

use matyan_core::ActorKind;
use matyan_engine::{Engine, SessionState};
use serde_json::Value;

use crate::output::NoticeOut;

/// The session file of the engine's actor, if it is an agent with a session.
pub fn path(engine: &Engine) -> Option<PathBuf> {
    let a = engine.actor();
    if a.kind != ActorKind::Agent || a.session.is_none() {
        return None;
    }
    let hash = matyan_core::canonical::sha256_hex(engine.actor_id().as_bytes());
    Some(
        engine
            .locations()
            .state_dir
            .join("sessions")
            .join(format!("{}.json", &hash[..12])),
    )
}

/// Loads the session (a new one if there is none or it can't be read).
pub fn load(engine: &Engine) -> Option<SessionState> {
    let p = path(engine)?;
    let state = std::fs::read(&p)
        .ok()
        .and_then(|b| serde_json::from_slice::<SessionState>(&b).ok())
        .filter(|s| s.actor == engine.actor_id())
        .unwrap_or_else(|| SessionState::new(engine.actor_id()));
    Some(state)
}

/// Saves the session atomically (temp file and rename).
pub fn save(engine: &Engine, s: &SessionState) {
    let Some(p) = path(engine) else { return };
    let Some(dir) = p.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let Ok(bytes) = serde_json::to_vec(s) else {
        return;
    };
    // One temp file per process: two commands of the same session running at once must not
    // write into the same temp file, or one could rename the other's half-written file into
    // place (a torn session file reads as a new session).
    let tmp = dir.join(format!(
        ".{}.{}.tmp",
        p.file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default(),
        std::process::id()
    ));
    // A failed write (a full disk) or rename leaves no temp file behind.
    if std::fs::write(&tmp, bytes).is_err() || std::fs::rename(&tmp, &p).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Records what a command's result tells about this session.
pub fn record(s: &mut SessionState, me: &str, json: &serde_json::Map<String, Value>) {
    let wrote = json
        .get("write")
        .is_some_and(|w| w.get("change").is_some_and(Value::is_string));
    // Every ticket a write of this command changed is touched, as the MCP server records
    // it: also the writes of `comment`, `handoff`, `ask --block` and `resolve`, whose results
    // don't carry the ticket. Conflict notices follow the touched tickets.
    let writes = json.get("write").into_iter().chain(
        json.get("writes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten(),
    );
    for w in writes {
        if w.get("change").is_some_and(Value::is_string)
            && let Some(id) = w.get("ticket").and_then(Value::as_str)
        {
            s.record_write(id);
        }
    }
    let mut tickets: Vec<&Value> = Vec::new();
    if let Some(t) = json.get("ticket") {
        tickets.push(t);
    }
    for t in tickets {
        let Some(id) = t.get("id").and_then(Value::as_str) else {
            continue;
        };
        if wrote {
            s.record_write(id);
        }
        match t.get("claim") {
            Some(c) if c.get("actor").and_then(Value::as_str) == Some(me) => {
                let since = c.get("since").and_then(Value::as_str).unwrap_or("");
                s.record_claim(id, since, 0);
            }
            _ if wrote => s.record_release(id),
            _ => {}
        }
        if t.get("desc_head").is_some() {
            s.record_desc_base(id, t.get("desc_head").and_then(Value::as_str));
        }
    }
    if wrote
        && let Some(id) = json
            .get("ask")
            .and_then(|a| a.get("id"))
            .and_then(Value::as_str)
    {
        s.record_ask(id);
    }
}

/// The session's event notices since its last command, as CLI notices.
pub fn notices(engine: &mut Engine, s: &mut SessionState) -> Vec<NoticeOut> {
    let view = matyan_engine::compact::View::new(engine.actor_id(), engine.now_ms());
    match engine.collect_notices(s) {
        Ok(ns) => ns
            .into_iter()
            .map(|n| {
                let line = matyan_engine::compact::notice_line(&view, &n);
                NoticeOut {
                    message: line.trim_start_matches("! ").to_string(),
                    kind: n.kind,
                    subject: n.subject,
                    line: Some(line),
                }
            })
            .collect(),
        Err(_) => Vec::new(),
    }
}
