//! The trust store `<matyan home>/trusted.toml` (ADR-0017, runtime.md section 13).
//!
//! ```toml
//! [[project]]
//! location = "branch:/home/alice/code/web/.git#matyan-data"
//! project = "web"
//! manifest = "/home/alice/code/web/.matyan.toml"
//! at = "2026-12-20T10:00:01.123Z"
//! how = "init"
//! ```
//!
//! Trust is keyed by the data location ([`Locations::location_key`]), not the manifest path, so
//! every worktree of a repo shares one decision. A project is trusted when an entry has its
//! location key *and* its project ID; a change of either (a moved or copied repo, an edited
//! manifest) makes it untrusted again. `manifest` records where trust was given, for display.
//! Unknown keys, at the top level and inside entries, are kept when the file is rewritten.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::fsutil;
use crate::locations::Locations;
use crate::lock::{Lock, LockOptions};

/// The file name in the Matyan home.
pub const TRUST_FILE: &str = "trusted.toml";

/// How trust was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrustHow {
    /// `matyan init` created the project here.
    Init,
    /// The human ran `matyan trust` or confirmed the prompt.
    Trust,
}

/// One trusted project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrustEntry {
    /// The location key: `branch:<G>#<b>`, `repo:<url>#<p>` or `dir:<canonical data dir>`.
    pub location: String,
    /// The project ID.
    pub project: String,
    /// The manifest path where trust was given (display only).
    pub manifest: String,
    /// When, RFC 3339 UTC.
    pub at: String,
    pub how: TrustHow,
    /// Unknown keys, kept.
    #[serde(flatten)]
    pub extra: toml::Table,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct TrustFile {
    #[serde(default, rename = "project", skip_serializing_if = "Vec::is_empty")]
    projects: Vec<TrustEntry>,
    #[serde(flatten)]
    extra: toml::Table,
}

/// The parsed trust store.
#[derive(Debug, Default)]
pub struct TrustStore {
    file: TrustFile,
}

impl TrustStore {
    /// `<home>/trusted.toml`.
    pub fn path(home: &Path) -> PathBuf {
        home.join(TRUST_FILE)
    }

    /// Reads the store; a missing file is an empty store.
    pub fn load(home: &Path) -> Result<Self> {
        let path = Self::path(home);
        let Some(text) = fsutil::read_text_optional(&path)? else {
            return Ok(Self::default());
        };
        let file = toml::from_str(&text).map_err(|e| Error::Config {
            path,
            message: format!("is not a valid trust store: {e}"),
        })?;
        Ok(TrustStore { file })
    }

    /// Writes the store atomically, creating `home` if needed.
    pub fn save(&self, home: &Path) -> Result<()> {
        fsutil::create_dir_all(home)?;
        let path = Self::path(home);
        let text = toml::to_string(&self.file).map_err(|e| Error::Config {
            path: path.clone(),
            message: format!("cannot be written: {e}"),
        })?;
        fsutil::write_atomic(&path, text.as_bytes())
    }

    /// Every entry.
    pub fn entries(&self) -> &[TrustEntry] {
        &self.file.projects
    }

    /// The entry that trusts `project` at `location`, if any.
    pub fn find(&self, location: &str, project: &str) -> Option<&TrustEntry> {
        self.file
            .projects
            .iter()
            .find(|e| e.location == location && e.project == project)
    }

    /// Whether `project` at `location` is trusted.
    pub fn is_trusted(&self, location: &str, project: &str) -> bool {
        self.find(location, project).is_some()
    }

    /// Adds an entry, replacing any entry for the same location.
    pub fn add(&mut self, entry: TrustEntry) {
        self.remove(&entry.location);
        self.file.projects.push(entry);
    }

    /// Removes the entry for `location`; `true` if there was one.
    pub fn remove(&mut self, location: &str) -> bool {
        let before = self.file.projects.len();
        self.file.projects.retain(|e| e.location != location);
        self.file.projects.len() != before
    }
}

/// Whether the project at `locs` is trusted on this machine.
pub fn is_trusted(home: &Path, locs: &Locations) -> Result<bool> {
    Ok(TrustStore::load(home)?.is_trusted(&locs.location_key(), &locs.project))
}

/// Trusts the project at `locs` (`matyan init` passes [`TrustHow::Init`], `matyan trust`
/// [`TrustHow::Trust`]). The read-modify-write runs under `<home>/trusted.lock`.
pub fn trust(home: &Path, locs: &Locations, how: TrustHow) -> Result<TrustEntry> {
    let entry = TrustEntry {
        location: locs.location_key(),
        project: locs.project.clone(),
        manifest: fsutil::path_string(&locs.manifest_path),
        at: fsutil::format_utc(fsutil::now_ms()),
        how,
        extra: toml::Table::new(),
    };
    update(home, |store| store.add(entry.clone()))?;
    Ok(entry)
}

/// Revokes trust for the project at `locs` (`matyan trust --revoke`); `true` if it was trusted.
pub fn untrust(home: &Path, locs: &Locations) -> Result<bool> {
    let location = locs.location_key();
    let mut removed = false;
    update(home, |store| removed = store.remove(&location))?;
    Ok(removed)
}

fn update(home: &Path, change: impl FnOnce(&mut TrustStore)) -> Result<()> {
    fsutil::create_dir_all(home)?;
    let _lock = Lock::acquire(
        &home.join("trusted.lock"),
        &LockOptions::with_timeout(Duration::from_secs(10)),
    )?;
    let mut store = TrustStore::load(home)?;
    change(&mut store);
    store.save(home)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{DataLocation, MANIFEST_FILE_NAME, Manifest, ManifestFile};
    use std::fs;

    fn locations(dir: &Path, project: &str, data: &str, home: &Path) -> Locations {
        fs::create_dir_all(dir).unwrap();
        let path = dir.join(MANIFEST_FILE_NAME);
        Manifest::new(project, "wb", DataLocation::parse(data).unwrap())
            .unwrap()
            .write(&path)
            .unwrap();
        let m = ManifestFile::load(&path).unwrap();
        let locs = Locations::resolve(&m, home, None).unwrap();
        locs.prepare_data_dir().unwrap();
        locs
    }

    #[test]
    fn trust_then_revoke() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let locs = locations(&root.path().join("code"), "web", "dir:data", &home);
        assert!(!is_trusted(&home, &locs).unwrap());

        let entry = trust(&home, &locs, TrustHow::Init).unwrap();
        assert_eq!(entry.how, TrustHow::Init);
        assert!(is_trusted(&home, &locs).unwrap());
        let text = fs::read_to_string(TrustStore::path(&home)).unwrap();
        assert!(text.contains("[[project]]"), "{text}");
        assert!(text.contains("how = \"init\""), "{text}");

        // Trusting again replaces the entry instead of adding one.
        trust(&home, &locs, TrustHow::Trust).unwrap();
        assert_eq!(TrustStore::load(&home).unwrap().entries().len(), 1);

        assert!(untrust(&home, &locs).unwrap());
        assert!(!is_trusted(&home, &locs).unwrap());
        assert!(!untrust(&home, &locs).unwrap());
    }

    #[test]
    fn a_changed_project_or_location_is_untrusted_again() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let code = root.path().join("code");
        let locs = locations(&code, "web", "dir:data", &home);
        trust(&home, &locs, TrustHow::Init).unwrap();

        // The manifest now names another project.
        let renamed = locations(&code, "web2", "dir:data", &home);
        assert!(!is_trusted(&home, &renamed).unwrap());
        // The manifest now points at another data dir.
        let moved_data = locations(&code, "web", "dir:elsewhere", &home);
        assert!(!is_trusted(&home, &moved_data).unwrap());
        // A copy of the repo at another path.
        let copy = locations(&root.path().join("copy"), "web", "dir:data", &home);
        assert!(!is_trusted(&home, &copy).unwrap());
        // The original is still trusted.
        let original = locations(&code, "web", "dir:data", &home);
        assert!(is_trusted(&home, &original).unwrap());
    }

    #[test]
    fn worktrees_share_trust_through_the_location_key() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let url = "https://example.com/data.git";
        let a = locations(
            &root.path().join("a"),
            "web",
            &format!("repo:{url}#web"),
            &home,
        );
        let b = locations(
            &root.path().join("b"),
            "web",
            &format!("repo:{url}#web"),
            &home,
        );
        trust(&home, &a, TrustHow::Trust).unwrap();
        assert!(is_trusted(&home, &b).unwrap());
    }

    #[test]
    fn unknown_keys_are_kept() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        fs::create_dir_all(&home).unwrap();
        fs::write(
            TrustStore::path(&home),
            "version = 7\n[[project]]\nlocation = \"dir:/x\"\nproject = \"x\"\nmanifest = \"/x/.matyan.toml\"\nat = \"2026-12-20T10:00:01.123Z\"\nhow = \"trust\"\nnote = \"kept\"\n",
        )
        .unwrap();
        let locs = locations(&root.path().join("code"), "web", "dir:data", &home);
        trust(&home, &locs, TrustHow::Init).unwrap();
        let store = TrustStore::load(&home).unwrap();
        assert_eq!(store.entries().len(), 2);
        let old = store.find("dir:/x", "x").unwrap();
        assert_eq!(old.extra["note"].as_str(), Some("kept"));
        let text = fs::read_to_string(TrustStore::path(&home)).unwrap();
        assert!(text.contains("version = 7"), "{text}");
    }

    #[test]
    fn a_broken_store_is_an_error() {
        let root = tempfile::tempdir().unwrap();
        fs::write(TrustStore::path(root.path()), "[[project]]\nlocation = 1\n").unwrap();
        let err = TrustStore::load(root.path()).unwrap_err();
        assert!(err.to_string().contains("not a valid trust store"), "{err}");
    }
}
