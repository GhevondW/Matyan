//! `git --version` parsing and the minimum version (runtime.md section 9.2).

use std::fmt;

/// A git version, `major.minor.patch`. Vendor suffixes (`(Apple Git-155)`, `.windows.1`)
/// are dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GitVersion {
    /// Major version.
    pub major: u32,
    /// Minor version.
    pub minor: u32,
    /// Patch level (0 if git printed none).
    pub patch: u32,
}

impl GitVersion {
    /// The minimum version Matyan supports: 2.31, for `rev-parse --path-format=absolute`.
    pub const MINIMUM: GitVersion = GitVersion {
        major: 2,
        minor: 31,
        patch: 0,
    };

    /// Parses the output of `git --version`, for example `git version 2.50.1 (Apple Git-155)`
    /// or `git version 2.45.1.windows.1`.
    pub fn parse(output: &str) -> Option<GitVersion> {
        let rest = output.trim().strip_prefix("git version ")?;
        let word = rest.split_whitespace().next()?;
        let mut parts = word.split('.');
        let major = leading_number(parts.next()?)?;
        let minor = leading_number(parts.next()?)?;
        let patch = parts.next().and_then(leading_number).unwrap_or(0);
        Some(GitVersion {
            major,
            minor,
            patch,
        })
    }

    /// Whether this version is at least [`GitVersion::MINIMUM`].
    pub fn is_supported(self) -> bool {
        self >= GitVersion::MINIMUM
    }
}

/// The decimal digits at the start of `s` (so `0-rc1` gives 0), or `None` if there are none.
fn leading_number(s: &str) -> Option<u32> {
    let digits: String = s.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

impl fmt::Display for GitVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(major: u32, minor: u32, patch: u32) -> GitVersion {
        GitVersion {
            major,
            minor,
            patch,
        }
    }

    #[test]
    fn parses_vendor_versions() {
        let cases = [
            ("git version 2.50.1 (Apple Git-155)\n", v(2, 50, 1)),
            ("git version 2.45.1.windows.1", v(2, 45, 1)),
            ("git version 2.31.0", v(2, 31, 0)),
            ("git version 2.39.5", v(2, 39, 5)),
            ("git version 2.47.0-rc1", v(2, 47, 0)),
            ("git version 3.0", v(3, 0, 0)),
        ];
        for (text, want) in cases {
            assert_eq!(GitVersion::parse(text), Some(want), "{text}");
        }
        assert_eq!(GitVersion::parse("hub version 2.14"), None);
        assert_eq!(GitVersion::parse("git version"), None);
        assert_eq!(GitVersion::parse(""), None);
    }

    #[test]
    fn minimum_is_2_31() {
        assert!(v(2, 31, 0).is_supported());
        assert!(v(2, 50, 1).is_supported());
        assert!(v(3, 0, 0).is_supported());
        assert!(!v(2, 30, 9).is_supported());
        assert!(!v(1, 99, 0).is_supported());
    }
}
