//! Canonical JSON and change IDs (format.md 4.1 and 4.3).
//!
//! Canonical JSON is RFC 8785 restricted to ASCII object keys, integers in ±(2^53 − 1) and no
//! floats. `serde_json`'s default `Map` is a `BTreeMap`, so its compact output already sorts keys
//! by byte value and escapes strings the way RFC 8785 does; this module adds the restrictions and
//! the checks.

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::ids::ChangeId;

/// The largest integer magnitude allowed in canonical JSON: 2^53 − 1.
pub const MAX_SAFE_INT: i64 = (1 << 53) - 1;

/// Why a value or a byte string is not canonical JSON.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CanonicalError {
    #[error("floats are not allowed")]
    Float,
    #[error("integer out of range ±(2^53 − 1)")]
    IntegerRange,
    #[error("object key is not ASCII: {0:?}")]
    NonAsciiKey(String),
    #[error("not valid JSON: {0}")]
    Json(String),
    #[error("the file must end with exactly one line feed")]
    MissingFinalNewline,
    #[error("the bytes are not in canonical form")]
    NotCanonical,
}

/// Checks the restrictions that `serde_json` does not enforce by itself.
pub fn check_value(value: &Value) -> Result<(), CanonicalError> {
    match value {
        Value::Null | Value::Bool(_) | Value::String(_) => Ok(()),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if (-MAX_SAFE_INT..=MAX_SAFE_INT).contains(&i) {
                    Ok(())
                } else {
                    Err(CanonicalError::IntegerRange)
                }
            } else if n.as_u64().is_some() {
                Err(CanonicalError::IntegerRange)
            } else {
                Err(CanonicalError::Float)
            }
        }
        Value::Array(items) => items.iter().try_for_each(check_value),
        Value::Object(map) => {
            for (key, item) in map {
                if !key.is_ascii() {
                    return Err(CanonicalError::NonAsciiKey(key.clone()));
                }
                check_value(item)?;
            }
            Ok(())
        }
    }
}

/// Serializes a value to canonical JSON bytes (without the final line feed).
pub fn to_canonical(value: &Value) -> Result<Vec<u8>, CanonicalError> {
    check_value(value)?;
    serde_json::to_vec(value).map_err(|e| CanonicalError::Json(e.to_string()))
}

/// Parses the bytes of a change file: canonical JSON followed by exactly one line feed.
/// Returns the value and the canonical bytes (without the line feed).
pub fn parse_file_bytes(bytes: &[u8]) -> Result<(Value, &[u8]), CanonicalError> {
    let body = bytes
        .strip_suffix(b"\n")
        .ok_or(CanonicalError::MissingFinalNewline)?;
    let value: Value =
        serde_json::from_slice(body).map_err(|e| CanonicalError::Json(e.to_string()))?;
    let again = to_canonical(&value)?;
    if again != body {
        return Err(CanonicalError::NotCanonical);
    }
    Ok((value, body))
}

/// SHA-256 of `bytes`, as lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// The change ID: lowercase hex of the first 16 bytes of SHA-256 over the canonical bytes.
pub fn change_id(canonical: &[u8]) -> ChangeId {
    let digest = Sha256::digest(canonical);
    ChangeId::new_unchecked(hex(&digest[..16]))
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sorts_keys_and_drops_whitespace() {
        let v = json!({"b": 1, "a": [true, null, "x"]});
        assert_eq!(to_canonical(&v).unwrap(), br#"{"a":[true,null,"x"],"b":1}"#);
    }

    #[test]
    fn escapes_like_rfc_8785() {
        let v = json!("q\"b\\\u{8}\u{c}\n\r\t\u{1}\u{1f}\u{7f}é€😀");
        let out = String::from_utf8(to_canonical(&v).unwrap()).unwrap();
        assert_eq!(out, "\"q\\\"b\\\\\\b\\f\\n\\r\\t\\u0001\\u001f\u{7f}é€😀\"");
    }

    #[test]
    fn rejects_floats_big_ints_and_non_ascii_keys() {
        assert_eq!(check_value(&json!(1.5)), Err(CanonicalError::Float));
        assert_eq!(
            check_value(&json!(9_007_199_254_740_992_i64)),
            Err(CanonicalError::IntegerRange)
        );
        assert!(check_value(&json!(-9_007_199_254_740_991_i64)).is_ok());
        assert_eq!(
            check_value(&json!({"é": 1})),
            Err(CanonicalError::NonAsciiKey("é".into()))
        );
    }

    #[test]
    fn file_bytes_must_be_canonical_with_one_newline() {
        assert!(parse_file_bytes(b"{\"a\":1}\n").is_ok());
        assert_eq!(
            parse_file_bytes(b"{\"a\":1}"),
            Err(CanonicalError::MissingFinalNewline)
        );
        assert_eq!(
            parse_file_bytes(b"{\"a\": 1}\n"),
            Err(CanonicalError::NotCanonical)
        );
        assert_eq!(
            parse_file_bytes(b"{\"b\":1,\"a\":2}\n"),
            Err(CanonicalError::NotCanonical)
        );
        // A duplicate key parses (last wins) but does not round-trip.
        assert_eq!(
            parse_file_bytes(b"{\"a\":1,\"a\":2}\n"),
            Err(CanonicalError::NotCanonical)
        );
        // serde_json accepts trailing whitespace; the round-trip check rejects it.
        assert_eq!(
            parse_file_bytes(b"{\"a\":1}\n\n"),
            Err(CanonicalError::NotCanonical)
        );
        assert!(matches!(
            parse_file_bytes(b"{\"a\":\n"),
            Err(CanonicalError::Json(_))
        ));
    }

    #[test]
    fn change_id_is_32_hex_chars_of_sha256() {
        // SHA-256("") = e3b0c442 98fc1c14 9afbf4c8 996fb924 ...
        assert_eq!(change_id(b"").as_str(), "e3b0c44298fc1c149afbf4c8996fb924");
    }
}
