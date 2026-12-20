//! The global config `<matyan home>/config.toml` (runtime.md sections 1 and 2) and the settings
//! derived from it.
//!
//! ```toml
//! machine = "laptop"
//! human = "alice"
//! [sync]
//! timeout_s = 120      # per network git command
//! push_retries = 5
//! [lock]
//! timeout_s = 30       # write lock wait
//! ```
//!
//! Unknown keys are kept when the file is rewritten; comments are not.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::env::{Env, MAX_LOCK_TIMEOUT_S};
use crate::error::{Error, Result};
use crate::fsutil;
use crate::lock::{DEFAULT_LOCK_TIMEOUT, Lock, LockOptions};

/// The file name in the Matyan home.
pub const CONFIG_FILE: &str = "config.toml";
/// The default timeout of one network git command.
pub const DEFAULT_SYNC_TIMEOUT: Duration = Duration::from_secs(120);
/// The default number of push attempts in one sync.
pub const DEFAULT_PUSH_RETRIES: u32 = 5;
/// The machine name when nothing else gives one.
pub const FALLBACK_MACHINE: &str = "machine";
/// The human name when nothing else gives one.
pub const FALLBACK_HUMAN: &str = "human";

/// The content of `config.toml`, with typed access to the known keys.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GlobalConfig {
    table: toml::Table,
}

impl GlobalConfig {
    /// `<home>/config.toml`.
    pub fn path(home: &Path) -> PathBuf {
        home.join(CONFIG_FILE)
    }

    /// Reads `<home>/config.toml`; a missing file is an empty config. Known keys are checked.
    pub fn load(home: &Path) -> Result<Self> {
        let path = Self::path(home);
        match fsutil::read_text_optional(&path)? {
            None => Ok(Self::default()),
            Some(text) => Self::parse(&text, &path),
        }
    }

    /// Parses config text; `path` labels errors.
    pub fn parse(text: &str, path: &Path) -> Result<Self> {
        let table: toml::Table = text.parse().map_err(|e: toml::de::Error| Error::Config {
            path: path.to_path_buf(),
            message: format!("not valid TOML: {e}"),
        })?;
        let config = GlobalConfig { table };
        config.check().map_err(|message| Error::Config {
            path: path.to_path_buf(),
            message,
        })?;
        Ok(config)
    }

    /// Writes `<home>/config.toml` atomically, creating `home` if needed.
    pub fn save(&self, home: &Path) -> Result<()> {
        fsutil::create_dir_all(home)?;
        let path = Self::path(home);
        let text = toml::to_string(&self.table).map_err(|e| Error::Config {
            path: path.clone(),
            message: format!("cannot be written: {e}"),
        })?;
        fsutil::write_atomic(&path, text.as_bytes())
    }

    /// The whole table, unknown keys included.
    pub fn table(&self) -> &toml::Table {
        &self.table
    }

    /// `machine`, if set.
    pub fn machine(&self) -> Option<&str> {
        self.table.get("machine").and_then(toml::Value::as_str)
    }

    /// `human`, if set.
    pub fn human(&self) -> Option<&str> {
        self.table.get("human").and_then(toml::Value::as_str)
    }

    /// Sets `machine`; it must follow the actor-name rules (format.md section 4.2).
    pub fn set_machine(&mut self, name: &str) -> Result<()> {
        self.set_name("machine", name)
    }

    /// Sets `human`; it must follow the actor-name rules (format.md section 4.2).
    pub fn set_human(&mut self, name: &str) -> Result<()> {
        self.set_name("human", name)
    }

    /// `[lock] timeout_s`, if set.
    pub fn lock_timeout(&self) -> Option<Duration> {
        self.int("lock", "timeout_s")
            .map(|s| Duration::from_secs(s as u64))
    }

    /// `[sync] timeout_s`, if set.
    pub fn sync_timeout(&self) -> Option<Duration> {
        self.int("sync", "timeout_s")
            .map(|s| Duration::from_secs(s as u64))
    }

    /// `[sync] push_retries`, if set.
    pub fn push_retries(&self) -> Option<u32> {
        self.int("sync", "push_retries").map(|n| n as u32)
    }

    fn set_name(&mut self, key: &str, name: &str) -> Result<()> {
        if !is_actor_name(name) {
            return Err(Error::Config {
                path: PathBuf::from(CONFIG_FILE),
                message: bad_name_message(key, name),
            });
        }
        self.table
            .insert(key.into(), toml::Value::String(name.into()));
        Ok(())
    }

    fn int(&self, table: &str, key: &str) -> Option<i64> {
        self.table.get(table)?.get(key)?.as_integer()
    }

    /// Checks the known keys; unknown keys are allowed.
    fn check(&self) -> Result<(), String> {
        for key in ["machine", "human"] {
            match self.table.get(key) {
                None => {}
                Some(toml::Value::String(s)) if is_actor_name(s) => {}
                Some(toml::Value::String(s)) => return Err(bad_name_message(key, s)),
                Some(other) => return Err(format!("`{key}` must be a string, not {other}")),
            }
        }
        for (table, key, max) in [
            ("sync", "timeout_s", 86_400),
            ("sync", "push_retries", 100),
            ("lock", "timeout_s", MAX_LOCK_TIMEOUT_S as i64),
        ] {
            check_int(&self.table, table, key, max)?;
        }
        Ok(())
    }
}

fn check_int(t: &toml::Table, table: &str, key: &str, max: i64) -> Result<(), String> {
    let Some(section) = t.get(table) else {
        return Ok(());
    };
    let Some(section) = section.as_table() else {
        return Err(format!("`{table}` must be a table"));
    };
    match section.get(key) {
        None => Ok(()),
        Some(toml::Value::Integer(n)) if (0..=max).contains(n) => Ok(()),
        Some(other) => Err(format!(
            "`{table}.{key}` must be an integer from 0 to {max}, not {other}"
        )),
    }
}

fn bad_name_message(key: &str, name: &str) -> String {
    format!(
        "`{key}` is {name:?}; it must be 1 to 64 characters without `/`, `#` or control \
         characters"
    )
}

/// The settings a process works with: config values with environment overrides and defaults
/// applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The machine part of every actor ID.
    pub machine: String,
    /// The name the CLI and the TUI write as.
    pub human: String,
    /// The write-lock wait.
    pub lock_timeout: Duration,
    /// The timeout of one network git command.
    pub sync_timeout: Duration,
    /// Push attempts in one sync.
    pub push_retries: u32,
}

impl Settings {
    /// Loads the settings (runtime.md section 1):
    ///
    /// - machine: `MATYAN_MACHINE`, then `machine` in `config.toml`, then the host name
    ///   ([`default_machine_name`]). A derived host name is written into `config.toml`, so it
    ///   stays stable when the OS renames the host.
    /// - human: `MATYAN_HUMAN`, then `human`, then the OS user name ([`default_human_name`]).
    /// - lock timeout: `MATYAN_LOCK_TIMEOUT`, then `[lock] timeout_s`, then 30 s.
    /// - sync timeout and push retries: `[sync]`, then 120 s and 5.
    pub fn load(home: &Path, env: &Env) -> Result<Self> {
        let config = GlobalConfig::load(home)?;
        let machine = match env_name(&env.matyan_machine, "MATYAN_MACHINE")? {
            Some(m) => m,
            None => match config.machine() {
                Some(m) => m.to_string(),
                None => remember_machine(home, &default_machine_name(env))?,
            },
        };
        let human = match env_name(&env.matyan_human, "MATYAN_HUMAN")? {
            Some(h) => h,
            None => config
                .human()
                .map(str::to_string)
                .unwrap_or_else(|| default_human_name(env)),
        };
        Ok(Settings {
            machine,
            human,
            lock_timeout: env
                .lock_timeout()?
                .or(config.lock_timeout())
                .unwrap_or(DEFAULT_LOCK_TIMEOUT),
            sync_timeout: config.sync_timeout().unwrap_or(DEFAULT_SYNC_TIMEOUT),
            push_retries: config.push_retries().unwrap_or(DEFAULT_PUSH_RETRIES),
        })
    }
}

/// An environment override of an actor name, checked.
fn env_name(value: &Option<String>, name: &'static str) -> Result<Option<String>> {
    match value {
        None => Ok(None),
        Some(v) if is_actor_name(v) => Ok(Some(v.clone())),
        Some(v) => Err(Error::EnvVar {
            name,
            message: format!(
                "is {v:?}; it must be 1 to 64 characters without `/`, `#` or control characters"
            ),
        }),
    }
}

/// Writes a derived machine name into `config.toml`, unless another process did first; returns
/// the name now in the file. The read-modify-write runs under `<home>/config.lock`.
fn remember_machine(home: &Path, derived: &str) -> Result<String> {
    fsutil::create_dir_all(home)?;
    let _lock = Lock::acquire(
        &home.join("config.lock"),
        &LockOptions::with_timeout(Duration::from_secs(10)),
    )?;
    let mut config = GlobalConfig::load(home)?;
    if let Some(m) = config.machine() {
        return Ok(m.to_string());
    }
    config.set_machine(derived)?;
    config.save(home)?;
    Ok(derived.to_string())
}

/// The actor-name rule for `name`, `machine` and `session` (format.md section 4.2): 1 to 64
/// characters, no `/`, `#` or control characters.
pub fn is_actor_name(s: &str) -> bool {
    (1..=64).contains(&s.chars().count())
        && !s.chars().any(|c| c == '/' || c == '#' || c.is_control())
}

/// Makes any text an actor name (runtime.md section 1): `/`, `#` and control characters become
/// `-`, and it is cut to 64 characters. `None` if the text is empty.
pub fn sanitize_actor_name(raw: &str) -> Option<String> {
    let s: String = raw
        .chars()
        .map(|c| {
            if c == '/' || c == '#' || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .take(64)
        .collect();
    (!s.is_empty()).then_some(s)
}

/// A host name as a machine name (runtime.md section 1): up to the first `.`, lowercased, with
/// characters outside `[a-z0-9-]` replaced by `-`, cut to 64 characters. `None` if nothing is left.
pub fn sanitize_host_name(raw: &str) -> Option<String> {
    let short = raw.trim().split('.').next().unwrap_or("");
    let s: String = short
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .take(64)
        .collect();
    (!s.is_empty()).then_some(s)
}

/// The machine name when none is configured: the `hostname` command's output, else
/// `COMPUTERNAME`/`HOSTNAME`, each through [`sanitize_host_name`]; else `machine`.
pub fn default_machine_name(env: &Env) -> String {
    (env.hostname)()
        .and_then(|h| sanitize_host_name(&h))
        .or_else(|| env.host.as_deref().and_then(sanitize_host_name))
        .unwrap_or_else(|| FALLBACK_MACHINE.to_string())
}

/// The human name when none is configured: the OS user name (`USER`/`USERNAME`) through
/// [`sanitize_actor_name`], else `human`.
pub fn default_human_name(env: &Env) -> String {
    env.user
        .as_deref()
        .and_then(sanitize_actor_name)
        .unwrap_or_else(|| FALLBACK_HUMAN.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn env_with_host(hostname: fn() -> Option<String>) -> Env {
        Env {
            hostname,
            ..Env::default()
        }
    }

    #[test]
    fn host_names_become_machine_names() {
        assert_eq!(
            sanitize_host_name("Ghevonds-MacBook-Pro.local").as_deref(),
            Some("ghevonds-macbook-pro")
        );
        assert_eq!(
            sanitize_host_name("BOX_1 (x)").as_deref(),
            Some("box-1--x-")
        );
        assert_eq!(sanitize_host_name(".local"), None);
        assert_eq!(sanitize_host_name(&"a".repeat(100)).unwrap().len(), 64);
    }

    #[test]
    fn actor_names_are_sanitized() {
        assert_eq!(
            sanitize_actor_name("claude/code#1").as_deref(),
            Some("claude-code-1")
        );
        assert_eq!(sanitize_actor_name("a\u{7}b").as_deref(), Some("a-b"));
        assert_eq!(sanitize_actor_name(""), None);
        assert!(is_actor_name("alice"));
        assert!(!is_actor_name("a/b"));
        assert!(!is_actor_name(&"x".repeat(65)));
    }

    #[test]
    fn default_names_fall_back_in_order() {
        let env = env_with_host(|| Some("Laptop.lan".into()));
        assert_eq!(default_machine_name(&env), "laptop");
        let mut env = Env {
            host: Some("WIN-PC".into()),
            ..Env::default()
        };
        assert_eq!(default_machine_name(&env), "win-pc");
        env.host = None;
        assert_eq!(default_machine_name(&env), "machine");

        env.user = Some("alice".into());
        assert_eq!(default_human_name(&env), "alice");
        env.user = None;
        assert_eq!(default_human_name(&env), "human");
    }

    #[test]
    fn settings_use_defaults_and_remember_the_machine() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let env = Env {
            user: Some("alice".into()),
            ..env_with_host(|| Some("Studio.local".into()))
        };
        let s = Settings::load(&home, &env).unwrap();
        assert_eq!(s.machine, "studio");
        assert_eq!(s.human, "alice");
        assert_eq!(s.lock_timeout, Duration::from_secs(30));
        assert_eq!(s.sync_timeout, Duration::from_secs(120));
        assert_eq!(s.push_retries, 5);
        // The derived machine name was written, so a renamed host keeps it.
        assert_eq!(GlobalConfig::load(&home).unwrap().machine(), Some("studio"));
        let renamed = env_with_host(|| Some("other".into()));
        assert_eq!(Settings::load(&home, &renamed).unwrap().machine, "studio");
    }

    #[test]
    fn environment_overrides_win() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(CONFIG_FILE),
            "machine = \"laptop\"\nhuman = \"alice\"\n[lock]\ntimeout_s = 5\n[sync]\ntimeout_s = 60\npush_retries = 2\n",
        )
        .unwrap();
        let mut env = Env::default();
        let s = Settings::load(dir.path(), &env).unwrap();
        assert_eq!((s.machine.as_str(), s.human.as_str()), ("laptop", "alice"));
        assert_eq!(s.lock_timeout, Duration::from_secs(5));
        assert_eq!(s.sync_timeout, Duration::from_secs(60));
        assert_eq!(s.push_retries, 2);

        env.matyan_machine = Some("ci-box".into());
        env.matyan_human = Some("bob".into());
        env.matyan_lock_timeout = Some("1".into());
        let s = Settings::load(dir.path(), &env).unwrap();
        assert_eq!((s.machine.as_str(), s.human.as_str()), ("ci-box", "bob"));
        assert_eq!(s.lock_timeout, Duration::from_secs(1));

        env.matyan_machine = Some("a/b".into());
        let err = Settings::load(dir.path(), &env).unwrap_err().to_string();
        assert!(err.starts_with("MATYAN_MACHINE"), "{err}");
    }

    #[test]
    fn unknown_keys_survive_a_rewrite() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(CONFIG_FILE),
            "theme = \"dark\"\n[sync]\npush_retries = 3\nfuture = true\n",
        )
        .unwrap();
        let mut c = GlobalConfig::load(dir.path()).unwrap();
        c.set_human("alice").unwrap();
        c.save(dir.path()).unwrap();
        let back = GlobalConfig::load(dir.path()).unwrap();
        assert_eq!(back.human(), Some("alice"));
        assert_eq!(back.push_retries(), Some(3));
        assert_eq!(back.table()["theme"].as_str(), Some("dark"));
        assert_eq!(back.table()["sync"]["future"].as_bool(), Some(true));
    }

    #[test]
    fn bad_values_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        for (text, needle) in [
            ("machine = \"a/b\"", "`machine`"),
            ("human = 3", "`human` must be a string"),
            ("[lock]\ntimeout_s = -1", "`lock.timeout_s`"),
            ("[sync]\npush_retries = \"x\"", "`sync.push_retries`"),
            ("sync = 1", "`sync` must be a table"),
            ("= broken", "not valid TOML"),
        ] {
            fs::write(dir.path().join(CONFIG_FILE), text).unwrap();
            let err = GlobalConfig::load(dir.path()).unwrap_err().to_string();
            assert!(err.contains(needle), "{text}: {err}");
        }
        let mut c = GlobalConfig::default();
        assert!(c.set_machine("").is_err());
    }
}
