//! The environment values this crate reads, captured once (runtime.md section 2).
//!
//! Functions here never read the process environment themselves: they take an [`Env`], so tests
//! can build one by hand and never touch global state. Production code calls
//! [`Env::from_process`].

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::error::{Error, Result};

/// Environment values, plus the host-name lookup.
#[derive(Debug, Clone)]
pub struct Env {
    /// `MATYAN_HOME`: the global directory.
    pub matyan_home: Option<PathBuf>,
    /// `MATYAN_MANIFEST`: the manifest to use, with no walk-up.
    pub matyan_manifest: Option<PathBuf>,
    /// `MATYAN_MACHINE`: overrides `machine` in `config.toml`.
    pub matyan_machine: Option<String>,
    /// `MATYAN_HUMAN`: overrides `human` in `config.toml`.
    pub matyan_human: Option<String>,
    /// `MATYAN_LOCK_TIMEOUT`: the write-lock wait in seconds, as written.
    pub matyan_lock_timeout: Option<String>,
    /// The user's home directory (`~`, `%USERPROFILE%` on Windows).
    pub home_dir: Option<PathBuf>,
    /// The OS user name: `USER`, else `USERNAME`.
    pub user: Option<String>,
    /// The host name from the environment: `COMPUTERNAME`, else `HOSTNAME`.
    pub host: Option<String>,
    /// Looks up the host name, normally by running the `hostname` command. Called only when no
    /// machine name is configured.
    pub hostname: fn() -> Option<String>,
}

impl Default for Env {
    /// An empty environment whose host-name lookup finds nothing. Meant for tests.
    fn default() -> Self {
        Env {
            matyan_home: None,
            matyan_manifest: None,
            matyan_machine: None,
            matyan_human: None,
            matyan_lock_timeout: None,
            home_dir: None,
            user: None,
            host: None,
            hostname: || None,
        }
    }
}

impl Env {
    /// Reads the process environment. Empty values count as unset.
    pub fn from_process() -> Self {
        Env {
            matyan_home: var("MATYAN_HOME").map(PathBuf::from),
            matyan_manifest: var("MATYAN_MANIFEST").map(PathBuf::from),
            matyan_machine: var("MATYAN_MACHINE"),
            matyan_human: var("MATYAN_HUMAN"),
            matyan_lock_timeout: var("MATYAN_LOCK_TIMEOUT"),
            home_dir: std::env::home_dir(),
            user: var("USER").or_else(|| var("USERNAME")),
            host: var("COMPUTERNAME").or_else(|| var("HOSTNAME")),
            hostname: hostname_command,
        }
    }

    /// The global directory: `MATYAN_HOME` if set, else `<home>/.matyan`. A relative
    /// `MATYAN_HOME` is made absolute against the current directory.
    pub fn matyan_home(&self) -> Result<PathBuf> {
        if let Some(home) = &self.matyan_home {
            return std::path::absolute(home).map_err(|e| Error::EnvVar {
                name: "MATYAN_HOME",
                message: format!("cannot be made absolute: {e}"),
            });
        }
        self.home_dir
            .as_ref()
            .map(|h| h.join(".matyan"))
            .ok_or(Error::HomeUnknown)
    }

    /// `MATYAN_LOCK_TIMEOUT` as a duration, if set. It must be a number of seconds from 0 to
    /// [`MAX_LOCK_TIMEOUT_S`], the range `[lock] timeout_s` allows, so the lock waits computed
    /// from it cannot overflow.
    pub fn lock_timeout(&self) -> Result<Option<Duration>> {
        let Some(raw) = &self.matyan_lock_timeout else {
            return Ok(None);
        };
        parse_seconds(raw.trim())
            .filter(|d| d.as_secs_f64() <= MAX_LOCK_TIMEOUT_S as f64)
            .map(Some)
            .ok_or_else(|| Error::EnvVar {
                name: "MATYAN_LOCK_TIMEOUT",
                message: format!(
                    "must be a number of seconds from 0 to {MAX_LOCK_TIMEOUT_S}, not {raw:?}"
                ),
            })
    }
}

/// The largest lock wait, in seconds, of `MATYAN_LOCK_TIMEOUT` and `[lock] timeout_s` (a day).
pub const MAX_LOCK_TIMEOUT_S: u64 = 86_400;

/// A non-negative, finite number of seconds (`30`, `0.5`) that fits a [`Duration`]. A value too
/// large for one (`1e20`) is refused instead of panicking.
fn parse_seconds(s: &str) -> Option<Duration> {
    let secs: f64 = s.parse().ok()?;
    if !secs.is_finite() || secs < 0.0 {
        return None;
    }
    Duration::try_from_secs_f64(secs).ok()
}

/// An environment variable as a non-empty UTF-8 string.
fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// Runs `hostname` and returns its trimmed output, or `None` if it fails or prints nothing.
pub fn hostname_command() -> Option<String> {
    let out = Command::new("hostname")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let name = String::from_utf8(out.stdout).ok()?;
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matyan_home_prefers_the_variable() {
        let mut env = Env {
            home_dir: Some(PathBuf::from("/home/alice")),
            ..Env::default()
        };
        assert_eq!(
            env.matyan_home().unwrap(),
            PathBuf::from("/home/alice/.matyan")
        );
        let dir = tempfile::tempdir().unwrap();
        env.matyan_home = Some(dir.path().to_path_buf());
        assert_eq!(env.matyan_home().unwrap(), dir.path());
        assert!(matches!(
            Env::default().matyan_home(),
            Err(Error::HomeUnknown)
        ));
    }

    #[test]
    fn lock_timeout_parses_seconds() {
        let mut env = Env::default();
        assert_eq!(env.lock_timeout().unwrap(), None);
        env.matyan_lock_timeout = Some("2.5".into());
        assert_eq!(
            env.lock_timeout().unwrap(),
            Some(Duration::from_millis(2500))
        );
        env.matyan_lock_timeout = Some("-1".into());
        assert!(env.lock_timeout().is_err());
        env.matyan_lock_timeout = Some("soon".into());
        let err = env.lock_timeout().unwrap_err().to_string();
        assert!(err.contains("MATYAN_LOCK_TIMEOUT"), "{err}");
        // Too large for a Duration: an error, not a panic.
        // Above a day, the `[lock] timeout_s` limit: an error, so the sync lock's wait (lock
        // timeout plus the git timeouts) cannot overflow.
        for huge in ["86401", "1.8e19", "1e20", "1e300"] {
            env.matyan_lock_timeout = Some(huge.into());
            assert!(env.lock_timeout().is_err(), "{huge}");
        }
        env.matyan_lock_timeout = Some("86400".into());
        assert_eq!(
            env.lock_timeout().unwrap(),
            Some(Duration::from_secs(86_400))
        );
    }
}
