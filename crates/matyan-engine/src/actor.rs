//! Who writes: the actor of every change (format.md section 4.2), as runtime.md section 1,
//! mcp.md section 2 and cli.md section 2 derive it.
//!
//! - The CLI writes as an agent when `MATYAN_AGENT` is set or `CLAUDECODE=1`, else as the
//!   human ([`cli_actor`]).
//! - The MCP server writes as an agent named by `MATYAN_AGENT` or the client's name, with a
//!   random session unless `MATYAN_SESSION` is set ([`mcp_actor`]).
//! - The TUI writes as the human ([`human_actor`]).

use std::collections::BTreeMap;

use matyan_core::ids::{ID_ALPHABET, encode_base32};
use matyan_core::{Actor, ActorKind};
use matyan_store::Settings;
use matyan_store::config::sanitize_actor_name;

/// The environment variables that choose the actor, captured once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActorEnv {
    /// `MATYAN_AGENT`.
    pub agent: Option<String>,
    /// `CLAUDECODE=1`.
    pub claudecode: bool,
    /// `MATYAN_SESSION`.
    pub session: Option<String>,
    /// `MATYAN_MODEL`.
    pub model: Option<String>,
}

impl ActorEnv {
    /// Reads the process environment. Empty values count as unset.
    pub fn from_process() -> Self {
        let var = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
        ActorEnv {
            agent: var("MATYAN_AGENT"),
            claudecode: var("CLAUDECODE").as_deref() == Some("1"),
            session: var("MATYAN_SESSION"),
            model: var("MATYAN_MODEL"),
        }
    }

    /// Whether the CLI writes as an agent (cli.md section 2).
    pub fn is_agent(&self) -> bool {
        self.agent.is_some() || self.claudecode
    }
}

/// Cleans a value for an actor field (mcp.md section 2): `/`, `#` and control characters become
/// `-`, cut to 64 characters; `None` if empty.
pub fn clean(raw: &str) -> Option<String> {
    sanitize_actor_name(raw)
}

/// The human actor: `MATYAN_HUMAN`, `human` in `config.toml`, or the OS user (already resolved
/// in [`Settings`]), on this machine, with no session.
pub fn human_actor(settings: &Settings) -> Actor {
    Actor {
        kind: ActorKind::Human,
        name: settings.human.clone(),
        machine: settings.machine.clone(),
        model: None,
        session: None,
        extra: BTreeMap::new(),
    }
}

/// An agent actor. `name` is cleaned; an empty or absent name becomes `agent`.
pub fn agent_actor(
    settings: &Settings,
    name: Option<&str>,
    session: Option<&str>,
    model: Option<&str>,
) -> Actor {
    Actor {
        kind: ActorKind::Agent,
        name: name.and_then(clean).unwrap_or_else(|| "agent".to_string()),
        machine: settings.machine.clone(),
        model: model.and_then(|m| {
            let m: String = m.chars().take(64).collect();
            (!m.is_empty()).then_some(m)
        }),
        session: session.and_then(clean),
        extra: BTreeMap::new(),
    }
}

/// The CLI's actor (cli.md section 2): an agent when `MATYAN_AGENT` is set or `CLAUDECODE=1`
/// (name `MATYAN_AGENT`, else `claude-code`), else the human. `recorded_model` is the model a
/// `resume --model` recorded for this session, used when `MATYAN_MODEL` is unset.
pub fn cli_actor(env: &ActorEnv, settings: &Settings, recorded_model: Option<&str>) -> Actor {
    if !env.is_agent() {
        return human_actor(settings);
    }
    let name = env
        .agent
        .clone()
        .or_else(|| env.claudecode.then(|| "claude-code".to_string()));
    agent_actor(
        settings,
        name.as_deref(),
        env.session.as_deref(),
        env.model.as_deref().or(recorded_model),
    )
}

/// The MCP server's actor (mcp.md section 2): `MATYAN_AGENT`, else the client's name; the
/// session is `MATYAN_SESSION`, else a new random one.
pub fn mcp_actor(env: &ActorEnv, settings: &Settings, client_name: Option<&str>) -> Actor {
    let name = env.agent.as_deref().or(client_name);
    let session = env.session.clone().unwrap_or_else(random_session);
    agent_actor(settings, name, Some(&session), env.model.as_deref())
}

/// 8 random characters of the ticket-ID alphabet, for a new MCP session.
pub fn random_session() -> String {
    let mut bytes = [0u8; 5];
    if getrandom::fill(&mut bytes).is_err() {
        // Fall back to the clock; a session only needs to differ from parallel ones.
        let t = crate::clock::system_now_ms().to_le_bytes();
        bytes.copy_from_slice(&t[..5]);
    }
    encode_base32(&bytes, 8)
}

/// The session derived from a hook's `session_id` (cli.md section 6.27): the first 8
/// characters of the base-32 form of its SHA-256.
pub fn session_from_hook_id(session_id: &str) -> String {
    let hex = matyan_core::canonical::sha256_hex(session_id.as_bytes());
    let bytes: Vec<u8> = (0..10)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap_or(0))
        .collect();
    let s = encode_base32(&bytes, 8);
    debug_assert!(s.bytes().all(|c| ID_ALPHABET.contains(&c)));
    s
}

/// "This agent" (mcp.md section 2): the actor ID without the session, `<machine>/<name>`.
pub fn agent_prefix(actor_id: &str) -> &str {
    actor_id.split_once('#').map_or(actor_id, |(p, _)| p)
}

/// Whether two actor IDs are the same agent (same machine and name, any session).
pub fn same_agent(a: &str, b: &str) -> bool {
    agent_prefix(a) == agent_prefix(b)
}
