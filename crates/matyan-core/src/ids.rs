//! Identifiers (format.md sections 4.2, 6, 7 and 8.7).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// The alphabet of ticket-ID suffixes and replica IDs: Crockford base32 in lowercase
/// (no `i`, `l`, `o` or `u`).
pub const ID_ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// Why an identifier is invalid.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid {kind}: {value:?}")]
pub struct IdError {
    pub kind: &'static str,
    pub value: String,
}

fn id_error(kind: &'static str, value: &str) -> IdError {
    IdError {
        kind,
        value: value.to_string(),
    }
}

/// Encodes random bytes as `len` characters of [`ID_ALPHABET`], 5 bits per character.
/// `bytes` must hold at least `ceil(5 * len / 8)` bytes.
pub fn encode_base32(bytes: &[u8], len: usize) -> String {
    let mut out = String::with_capacity(len);
    let mut acc: u32 = 0;
    let mut bits = 0;
    let mut iter = bytes.iter();
    while out.len() < len {
        if bits < 5 {
            let b = *iter.next().expect("encode_base32: not enough random bytes");
            acc = (acc << 8) | b as u32;
            bits += 8;
        }
        bits -= 5;
        out.push(ID_ALPHABET[((acc >> bits) & 31) as usize] as char);
    }
    out
}

/// `^[a-z][a-z0-9_]{0,31}$`: field names, note kinds, link kinds, status and type names.
pub fn is_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b[0].is_ascii_lowercase()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// A config key: one or more names joined by `.` (format.md section 7).
pub fn is_config_key(s: &str) -> bool {
    s.split('.').all(is_name)
}

/// A conflict ID: `cf-` and 12 lowercase hex characters (format.md 8.7).
pub fn is_conflict_id(s: &str) -> bool {
    s.strip_prefix("cf-").is_some_and(|h| {
        h.len() == 12
            && h.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    })
}

/// `^[a-z][a-z0-9]{0,7}$`: a ticket-ID prefix.
pub fn is_prefix(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 8
        && b[0].is_ascii_lowercase()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// `^[a-z0-9][a-z0-9-]{0,39}$`: a project ID.
pub fn is_project_id(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 40
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

macro_rules! string_id {
    ($(#[$doc:meta])* $name:ident, $kind:literal, $check:expr) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn parse(s: &str) -> Result<Self, IdError> {
                let check: fn(&str) -> bool = $check;
                if check(s) {
                    Ok(Self(s.to_string()))
                } else {
                    Err(id_error($kind, s))
                }
            }

            /// Wraps a string known to be valid. Used for values computed by this crate.
            pub fn new_unchecked(s: String) -> Self {
                debug_assert!(($check)(&s), "invalid {}: {s:?}", $kind);
                Self(s)
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = IdError;
            fn try_from(s: String) -> Result<Self, IdError> {
                Self::parse(&s)
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> String {
                id.0
            }
        }

        impl FromStr for $name {
            type Err = IdError;
            fn from_str(s: &str) -> Result<Self, IdError> {
                Self::parse(s)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }
    };
}

string_id!(
    /// A ticket ID such as `mt-7f3k9`: `^[a-z][a-z0-9]{0,7}-[0-9a-hjkmnp-tv-z]{4,12}$`.
    TicketId,
    "ticket ID",
    |s: &str| match s.split_once('-') {
        Some((prefix, suffix)) => {
            is_prefix(prefix)
                && (4..=12).contains(&suffix.len())
                && suffix.bytes().all(|c| ID_ALPHABET.contains(&c))
        }
        None => false,
    }
);

string_id!(
    /// A replica ID: `^[0-9a-z]{4,32}$`.
    ReplicaId,
    "replica ID",
    |s: &str| (4..=32).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
);

string_id!(
    /// A change ID: 32 lowercase hex characters (format.md 4.3).
    ChangeId,
    "change ID",
    |s: &str| s.len() == 32
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
);

impl TicketId {
    /// Builds `<prefix>-<suffix>`; both parts must be valid.
    pub fn from_parts(prefix: &str, suffix: &str) -> Result<Self, IdError> {
        Self::parse(&format!("{prefix}-{suffix}"))
    }

    /// The prefix before the `-`.
    pub fn prefix(&self) -> &str {
        self.0.split_once('-').map(|(p, _)| p).unwrap_or("")
    }
}

/// An op ID: `<change ID>/<index>` (format.md section 6). A change holds at most 1000 ops, so
/// the index is 0 to 999, in decimal without leading zeros.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct OpId {
    pub change: ChangeId,
    pub index: u32,
}

impl OpId {
    pub fn new(change: ChangeId, index: u32) -> Self {
        Self { change, index }
    }
}

impl fmt::Display for OpId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.change, self.index)
    }
}

impl FromStr for OpId {
    type Err = IdError;
    fn from_str(s: &str) -> Result<Self, IdError> {
        let err = || id_error("op ID", s);
        let (change, index) = s.split_once('/').ok_or_else(err)?;
        let change = ChangeId::parse(change).map_err(|_| err())?;
        if index.is_empty()
            || index.len() > 3
            || !index.bytes().all(|c| c.is_ascii_digit())
            || (index.len() > 1 && index.starts_with('0'))
        {
            return Err(err());
        }
        let index = index.parse().map_err(|_| err())?;
        Ok(OpId { change, index })
    }
}

impl TryFrom<String> for OpId {
    type Error = IdError;
    fn try_from(s: String) -> Result<Self, IdError> {
        s.parse()
    }
}

impl From<OpId> for String {
    fn from(id: OpId) -> String {
        id.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticket_ids() {
        assert!(TicketId::parse("mt-7f3k9").is_ok());
        assert!(TicketId::parse("lu-7f3k").is_ok());
        assert_eq!(TicketId::parse("mt-7f3k9").unwrap().prefix(), "mt");
        for bad in [
            "mt-7f3",
            "MT-7f3k9",
            "mt-7f3k9i",
            "mt_7f3k9",
            "-7f3k9",
            "abcdefghi-7f3k",
        ] {
            assert!(TicketId::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn op_ids_round_trip() {
        let s = "0123456789abcdef0123456789abcdef/12";
        let id: OpId = s.parse().unwrap();
        assert_eq!(id.index, 12);
        assert_eq!(id.to_string(), s);
        assert!(
            "0123456789abcdef0123456789abcdef/012"
                .parse::<OpId>()
                .is_err()
        );
        assert!("0123456789abcdef0123456789abcde/1".parse::<OpId>().is_err());
        assert!(
            "0123456789abcdef0123456789abcdef/999"
                .parse::<OpId>()
                .is_ok()
        );
        assert!(
            "0123456789abcdef0123456789abcdef/1000"
                .parse::<OpId>()
                .is_err()
        );
    }

    #[test]
    fn base32_encoding_uses_five_bits_per_char() {
        assert_eq!(encode_base32(&[0, 0, 0, 0, 0], 8), "00000000");
        assert_eq!(encode_base32(&[0xff; 5], 8), "zzzzzzzz");
        let s = encode_base32(&[0x12, 0x34, 0x56, 0x78], 5);
        assert_eq!(s.len(), 5);
        assert!(TicketId::from_parts("mt", &s).is_ok());
    }

    #[test]
    fn names_and_keys() {
        assert!(is_name("discovered_from"));
        assert!(!is_name("Discovered"));
        assert!(!is_name("9lives"));
        assert!(is_config_key("statuses"));
        assert!(is_config_key("ui.board.columns"));
        assert!(!is_config_key("ui..board"));
        assert!(!is_config_key(""));
        assert!(is_conflict_id("cf-0123456789ab"));
        assert!(!is_conflict_id("cf-0123456789aB"));
        assert!(is_project_id("matyan"));
        assert!(!is_project_id("-matyan"));
        assert!(is_prefix("mt"));
    }
}
