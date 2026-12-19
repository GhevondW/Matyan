//! Paths inside the data branch (runtime.md section 9.3).

/// The `.gitattributes` file name.
pub const ATTRIBUTES_FILE: &str = ".gitattributes";

/// The exact content of the `.gitattributes` that Matyan commits (format.md section 3):
/// `* -text` and a line feed.
pub const ATTRIBUTES_CONTENT: &[u8] = b"* -text\n";

/// The directory segment that makes a path an op path.
pub const OPS_SEGMENT: &str = "ops";

/// Whether `path` (`/`-separated, relative to the tree root) is an *op path*: a path with a
/// directory segment equal to `ops` (runtime.md section 9.3). A file that is itself named
/// `ops` is not.
pub fn is_op_path(path: &str) -> bool {
    let mut segments: Vec<&str> = path.split('/').collect();
    segments.pop();
    segments.contains(&OPS_SEGMENT)
}

/// Splits an op path at its first `ops` directory segment into the project directory and
/// the path relative to it, which is what format.md's validation takes:
/// `p/ops/2026-12/x.json` gives `("p", "ops/2026-12/x.json")`, and `ops/2026-12/x.json`
/// gives `("", "ops/2026-12/x.json")`. `None` for a non-op path.
pub fn split_op_path(path: &str) -> Option<(&str, &str)> {
    if !is_op_path(path) {
        return None;
    }
    if path.starts_with("ops/") {
        return Some(("", path));
    }
    let idx = path.find("/ops/")?;
    Some((&path[..idx], &path[idx + 1..]))
}

/// Whether the file name (the last segment) starts with `.`: temp files of the write path,
/// never committed (format.md section 3).
pub fn is_dot_file(path: &str) -> bool {
    path.rsplit('/').next().is_some_and(|n| n.starts_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn op_paths() {
        assert!(is_op_path("ops/2026-12/x.json"));
        assert!(is_op_path("proj/ops/2026-12/x.json"));
        assert!(is_op_path("a/b/ops/x"));
        assert!(!is_op_path("ops"));
        assert!(!is_op_path("proj/ops"));
        assert!(!is_op_path(".gitattributes"));
        assert!(!is_op_path("proj/.gitattributes"));
        assert!(!is_op_path("opsx/2026-12/x.json"));
        assert!(!is_op_path("README.md"));
    }

    #[test]
    fn splits() {
        assert_eq!(
            split_op_path("ops/2026-12/x.json"),
            Some(("", "ops/2026-12/x.json"))
        );
        assert_eq!(
            split_op_path("p/q/ops/2026-12/x.json"),
            Some(("p/q", "ops/2026-12/x.json"))
        );
        assert_eq!(split_op_path("p/README"), None);
        assert!(is_dot_file("ops/2026-12/.x.json.tmp"));
        assert!(!is_dot_file("ops/2026-12/x.json"));
    }
}
