//! Machine-level state that clients reach through the engine: the trust store, project
//! selection by ID (`--project`), the trust prompt's facts, and `~/.matyan/config.toml`
//! (`matyan config --machine`).

use std::path::PathBuf;
use std::time::Duration;

use matyan_store::config::GlobalConfig;
use matyan_store::{Env, Lock, LockOptions, TrustStore};
use serde::Serialize;
use serde_json::Value;

use crate::error::{Error, ErrorCode, Result};
use crate::open::Engine;

/// One entry of `~/.matyan/trusted.toml` (cli.md 6.2 `--list`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrustEntryDto {
    pub location: String,
    pub project: String,
    pub manifest: String,
    pub at: String,
    /// `init` or `trust`.
    pub how: String,
}

/// Every trust entry on this machine.
pub fn trust_entries(env: &Env) -> Result<Vec<TrustEntryDto>> {
    let home = env.matyan_home()?;
    Ok(TrustStore::load(&home)?
        .entries()
        .iter()
        .map(|e| TrustEntryDto {
            location: e.location.clone(),
            project: e.project.clone(),
            manifest: e.manifest.clone(),
            at: e.at.clone(),
            how: match e.how {
                matyan_store::TrustHow::Init => "init".into(),
                matyan_store::TrustHow::Trust => "trust".into(),
            },
        })
        .collect())
}

/// The manifest of a project known on this machine, by project ID (cli.md section 2,
/// `--project`): `E_NO_PROJECT` if none, `E_AMBIGUOUS` (listing the paths) if several.
pub fn manifest_for_project(env: &Env, project: &str) -> Result<PathBuf> {
    let mut paths: Vec<String> = trust_entries(env)?
        .into_iter()
        .filter(|e| e.project == project)
        .map(|e| e.manifest)
        .collect();
    paths.sort();
    paths.dedup();
    match paths.len() {
        0 => Err(Error::new(
            ErrorCode::NoProject,
            format!("no project {project} is known on this machine (see `matyan trust --list`)"),
        )),
        1 => Ok(PathBuf::from(paths.remove(0))),
        n => {
            let mut e = Error::new(
                ErrorCode::Ambiguous,
                format!(
                    "{n} manifests have project ID {project}: {}; use -C <dir>",
                    paths.join(", ")
                ),
            );
            e.matches = paths;
            Err(e)
        }
    }
}

/// What `matyan trust` shows before asking (runtime.md section 13).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrustInfo {
    pub project: String,
    pub prefix: String,
    pub manifest: String,
    /// The manifest was not created on this machine (no `init` entry for it).
    pub created_here: bool,
    pub data: String,
    pub location: String,
    pub remote: Option<String>,
    pub remote_url: Option<String>,
    pub tickets: u64,
    /// The first 20 lines of the project context.
    pub context: Option<String>,
    pub trusted: bool,
}

impl Engine {
    /// The facts of the trust prompt. Reading local data to show this is safe for a human.
    pub fn trust_info(&mut self) -> Result<TrustInfo> {
        let project = self.index.get_project()?;
        let context = crate::settings::ProjectSettings::from_project(&project)
            .context
            .map(|c| c.lines().take(20).collect::<Vec<_>>().join("\n"));
        let tickets = self.index.ticket_ids()?.len() as u64;
        let remote = self.remote().map(str::to_string);
        let remote_url = match (&self.git, &remote) {
            (Some(g), Some(r)) => g
                .repo
                .as_ref()
                .and_then(|repo| repo.remote_url(r).ok().flatten()),
            _ => None,
        };
        let manifest = self.locs.manifest_path.to_string_lossy().into_owned();
        let created_here = trust_entries(&self.env_for_home())?
            .iter()
            .any(|e| e.how == "init" && e.manifest == manifest);
        Ok(TrustInfo {
            project: self.locs.project.clone(),
            prefix: self.prefix().to_string(),
            manifest,
            created_here,
            data: self.data_string(),
            location: self.locs.location_key(),
            remote,
            remote_url,
            tickets,
            context,
            trusted: self.trusted,
        })
    }

    fn env_for_home(&self) -> Env {
        Env {
            matyan_home: Some(self.home.clone()),
            ..Env::default()
        }
    }
}

/// The keys of `matyan config --machine` (cli.md 6.22).
pub const MACHINE_KEYS: [&str; 5] = [
    "machine",
    "human",
    "sync.timeout_s",
    "sync.push_retries",
    "lock.timeout_s",
];

fn check_machine_key(key: &str) -> Result<()> {
    if MACHINE_KEYS.contains(&key) {
        Ok(())
    } else {
        Err(Error::arg(format!(
            "{key} is not a machine setting; keys: {}",
            MACHINE_KEYS.join(", ")
        )))
    }
}

/// A value of `~/.matyan/config.toml`, `null` when unset.
pub fn machine_config_get(env: &Env, key: &str) -> Result<Value> {
    check_machine_key(key)?;
    let home = env.matyan_home()?;
    let config = GlobalConfig::load(&home)?;
    let table = config.table();
    let v = match key.split_once('.') {
        None => table.get(key),
        Some((section, k)) => table
            .get(section)
            .and_then(|s| s.as_table())
            .and_then(|t| t.get(k)),
    };
    Ok(match v {
        None => Value::Null,
        Some(v) => {
            if let Some(s) = v.as_str() {
                Value::String(s.to_string())
            } else if let Some(i) = v.as_integer() {
                Value::from(i)
            } else if let Some(b) = v.as_bool() {
                Value::Bool(b)
            } else {
                Value::String(v.to_string())
            }
        }
    })
}

/// Every machine setting that is set.
pub fn machine_config_list(env: &Env) -> Result<Vec<(String, Value)>> {
    let mut out = Vec::new();
    for k in MACHINE_KEYS {
        let v = machine_config_get(env, k)?;
        if !v.is_null() {
            out.push((k.to_string(), v));
        }
    }
    Ok(out)
}

/// Sets (or, with `null`, removes) a machine setting.
pub fn machine_config_set(env: &Env, key: &str, value: &Value) -> Result<()> {
    check_machine_key(key)?;
    let home = env.matyan_home()?;
    // Read, change and save under `config.lock`, as the store's own writer does: without it
    // two writers lose each other's change, and `write_atomic` may remove the other's temp
    // file.
    let _lock = Lock::acquire(
        &home.join("config.lock"),
        &LockOptions::with_timeout(Duration::from_secs(10)),
    )?;
    let config = GlobalConfig::load(&home)?;
    let mut table = config.table().clone();
    let (section, k) = match key.split_once('.') {
        None => (None, key),
        Some((s, k)) => (Some(s), k),
    };
    match section {
        None => match value {
            Value::Null => {
                table.remove(k);
            }
            Value::String(s) => {
                table.insert(k.to_string(), s.clone().into());
            }
            other => {
                return Err(Error::arg(format!("{key} takes a string, not {other}")));
            }
        },
        Some(sec) => {
            let mut sub = match table.get(sec).and_then(|v| v.as_table()) {
                Some(t) => t.clone(),
                None => {
                    let mut empty = table.clone();
                    empty.clear();
                    empty
                }
            };
            match value {
                Value::Null => {
                    sub.remove(k);
                }
                Value::Number(n) if n.as_i64().is_some_and(|i| i >= 0) => {
                    sub.insert(k.to_string(), n.as_i64().unwrap_or(0).into());
                }
                other => {
                    return Err(Error::arg(format!(
                        "{key} takes a non-negative integer, not {other}"
                    )));
                }
            }
            table.insert(sec.to_string(), sub.into());
        }
    }
    let text = table.to_string();
    let path = GlobalConfig::path(&home);
    let checked = GlobalConfig::parse(&text, &path)?;
    checked.save(&home)?;
    Ok(())
}
