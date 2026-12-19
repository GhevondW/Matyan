//! Object IDs and object formats. Matyan never assumes SHA-1 (runtime.md section 9.2).

use std::fmt;
use std::str::FromStr;

use crate::error::GitError;

/// The hash function of a repository: `git rev-parse --show-object-format`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObjectFormat {
    /// 40 hex characters.
    Sha1,
    /// 64 hex characters.
    Sha256,
}

impl ObjectFormat {
    /// Every format this crate knows, for tests and loops.
    pub const ALL: [ObjectFormat; 2] = [ObjectFormat::Sha1, ObjectFormat::Sha256];

    /// The number of hex characters in an object ID of this format.
    pub fn hex_len(self) -> usize {
        match self {
            ObjectFormat::Sha1 => 40,
            ObjectFormat::Sha256 => 64,
        }
    }

    /// The name git uses (`sha1`, `sha256`), as in `--object-format=<name>`.
    pub fn name(self) -> &'static str {
        match self {
            ObjectFormat::Sha1 => "sha1",
            ObjectFormat::Sha256 => "sha256",
        }
    }

    /// Parses git's name of a format.
    pub fn from_name(name: &str) -> Option<ObjectFormat> {
        match name {
            "sha1" => Some(ObjectFormat::Sha1),
            "sha256" => Some(ObjectFormat::Sha256),
            _ => None,
        }
    }

    /// The all-zero ID of this format, which git uses for "no object" (for example the
    /// removal record `0 <zero id> TAB <path>` of `update-index --index-info`).
    pub fn null_id(self) -> ObjectId {
        ObjectId("0".repeat(self.hex_len()))
    }
}

impl fmt::Display for ObjectFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A full git object ID: 40 (SHA-1) or 64 (SHA-256) lowercase hex characters.
///
/// Abbreviated IDs are never accepted. The format follows from the length.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObjectId(String);

impl ObjectId {
    /// Parses a full object ID. Uppercase hex is accepted and lowercased.
    pub fn parse(s: &str) -> Result<ObjectId, GitError> {
        let ok_len = s.len() == 40 || s.len() == 64;
        if !ok_len || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(GitError::Parse {
                command: "object id".into(),
                detail: format!("not a full object id: {s:?}"),
            });
        }
        Ok(ObjectId(s.to_ascii_lowercase()))
    }

    /// The hex string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The object format implied by the length.
    pub fn format(&self) -> ObjectFormat {
        if self.0.len() == 64 {
            ObjectFormat::Sha256
        } else {
            ObjectFormat::Sha1
        }
    }

    /// Whether this is the all-zero ID.
    pub fn is_null(&self) -> bool {
        self.0.bytes().all(|b| b == b'0')
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ObjectId({})", self.0)
    }
}

impl FromStr for ObjectId {
    type Err = GitError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ObjectId::parse(s)
    }
}

impl AsRef<str> for ObjectId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// Parses the single object ID that a command printed on stdout (trailing newline allowed).
pub(crate) fn parse_single(command: &str, stdout: &[u8]) -> Result<ObjectId, GitError> {
    let text = String::from_utf8_lossy(stdout);
    let line = text.trim();
    ObjectId::parse(line).map_err(|_| GitError::Parse {
        command: command.to_string(),
        detail: format!("expected one object id, got {line:?}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_both_lengths_and_rejects_others() {
        let sha1 = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
        let sha256 = "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321";
        assert_eq!(ObjectId::parse(sha1).unwrap().format(), ObjectFormat::Sha1);
        assert_eq!(
            ObjectId::parse(sha256).unwrap().format(),
            ObjectFormat::Sha256
        );
        assert_eq!(
            ObjectId::parse(&sha1.to_uppercase()).unwrap().as_str(),
            sha1
        );
        assert!(ObjectId::parse("4b825dc").is_err());
        assert!(ObjectId::parse(&format!("{sha1}0")).is_err());
        assert!(ObjectId::parse(&"g".repeat(40)).is_err());
        assert!(ObjectId::parse("").is_err());
    }

    #[test]
    fn null_ids() {
        for f in ObjectFormat::ALL {
            let z = f.null_id();
            assert_eq!(z.as_str().len(), f.hex_len());
            assert!(z.is_null());
            assert_eq!(z.format(), f);
            assert_eq!(ObjectFormat::from_name(f.name()), Some(f));
        }
    }
}
