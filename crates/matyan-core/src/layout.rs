//! Where change files live inside a project directory (format.md section 3).

use crate::hlc::Hlc;
use crate::ids::ChangeId;

/// The directory under the project directory that holds every change file.
pub const OPS_DIR: &str = "ops";

/// The file name of a change: `<YYYYMMDD>T<HHMMSSmmm>Z-<counter>-<id>.json`.
pub fn file_name(hlc: Hlc, id: &ChangeId) -> String {
    format!("{}-{}.json", hlc.file_stamp(), id)
}

/// The path of a change relative to the project directory, with `/` separators:
/// `ops/<YYYY-MM>/<file name>`.
pub fn relative_path(hlc: Hlc, id: &ChangeId) -> String {
    format!("{OPS_DIR}/{}/{}", hlc.month_dir(), file_name(hlc, id))
}

/// The parts of a change file name: the timestamp-and-counter stamp and the change ID.
/// Returns `None` if the name does not have the shape of a change file name.
pub fn split_file_name(name: &str) -> Option<(&str, &str)> {
    let stem = name.strip_suffix(".json")?;
    let (stamp, id) = stem.rsplit_once('-')?;
    if id.len() == 32 {
        Some((stamp, id))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_follow_the_hlc() {
        let id = ChangeId::parse("3f9a0c2e1b7d4a6f8e5c9b0a1d2e3f40").unwrap();
        let hlc: Hlc = "2026-12-20T00:01:12.004Z/0".parse().unwrap();
        assert_eq!(
            relative_path(hlc, &id),
            "ops/2026-12/20261220T000112004Z-0-3f9a0c2e1b7d4a6f8e5c9b0a1d2e3f40.json"
        );
        let name = file_name(hlc, &id);
        assert_eq!(
            split_file_name(&name),
            Some(("20261220T000112004Z-0", "3f9a0c2e1b7d4a6f8e5c9b0a1d2e3f40"))
        );
        assert_eq!(split_file_name("notes.txt"), None);
    }
}
