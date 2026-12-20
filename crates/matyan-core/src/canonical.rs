//! Canonical JSON and change IDs (format.md 4.1 and 4.3).
//!
//! Canonical JSON is RFC 8785 restricted to ASCII object keys, integers in ±(2^53 − 1), no floats
//! and at most 64 levels of arrays and objects. This module has its own strict parser, which
//! reports the error codes of `docs/spec/testvectors/README.md`, and its own serializer, which
//! sorts keys itself (so it does not depend on how `serde_json::Map` orders them).

use serde_json::{Map, Number, Value};
use sha2::{Digest, Sha256};

use crate::ids::ChangeId;

/// The largest integer magnitude allowed in canonical JSON: 2^53 − 1.
pub const MAX_SAFE_INT: i64 = (1 << 53) - 1;

/// The deepest nesting of arrays and objects allowed; the top-level value is depth 1.
pub const MAX_DEPTH: usize = 64;

/// Why a value or a byte string is not canonical JSON. [`CanonicalError::code`] gives the error
/// code of the test vectors (`encoding`, `syntax`, `depth`, `duplicate_key`, `key`, `number`,
/// `not_canonical`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CanonicalError {
    /// Not UTF-8 (including overlong forms and encoded surrogates), or a `\u` escape that is a
    /// lone surrogate.
    #[error("not UTF-8: {0}")]
    Encoding(String),
    /// Not RFC 8259 JSON.
    #[error("not JSON: {0}")]
    Syntax(String),
    /// Arrays and objects nest more than [`MAX_DEPTH`] deep.
    #[error("arrays and objects nest more than 64 deep")]
    Depth,
    /// An object has the same key twice (compared after unescaping).
    #[error("duplicate object key {0:?}")]
    DuplicateKey(String),
    /// An object key is not ASCII.
    #[error("object key is not ASCII: {0:?}")]
    NonAsciiKey(String),
    /// A number with a fraction or an exponent.
    #[error("floats are not allowed")]
    Float,
    /// An integer outside ±(2^53 − 1).
    #[error("integer out of range ±(2^53 − 1)")]
    IntegerRange,
    /// `-0`.
    #[error("-0 is not allowed")]
    NegativeZero,
    /// The bytes are canonical JSON but the final line feed is missing.
    #[error("the file must end with exactly one line feed")]
    MissingFinalNewline,
    /// Valid JSON, but not byte-equal to its canonical serialization plus one line feed.
    #[error("the bytes are not in canonical form")]
    NotCanonical,
}

impl CanonicalError {
    /// The error code of `docs/spec/testvectors/README.md`.
    pub fn code(&self) -> &'static str {
        match self {
            CanonicalError::Encoding(_) => "encoding",
            CanonicalError::Syntax(_) => "syntax",
            CanonicalError::Depth => "depth",
            CanonicalError::DuplicateKey(_) => "duplicate_key",
            CanonicalError::NonAsciiKey(_) => "key",
            CanonicalError::Float | CanonicalError::IntegerRange | CanonicalError::NegativeZero => {
                "number"
            }
            CanonicalError::MissingFinalNewline | CanonicalError::NotCanonical => "not_canonical",
        }
    }
}

// ---------------------------------------------------------------- serializer

/// Checks that a value can be written as canonical JSON.
pub fn check_value(value: &Value) -> Result<(), CanonicalError> {
    let mut sink = Vec::new();
    write_value(value, &mut sink, 1, MAX_DEPTH)
}

/// Serializes a value to canonical JSON bytes (without the final line feed).
pub fn to_canonical(value: &Value) -> Result<Vec<u8>, CanonicalError> {
    let mut out = Vec::with_capacity(256);
    write_value(value, &mut out, 1, MAX_DEPTH)?;
    Ok(out)
}

/// Serializes a value by the rules of [`to_canonical`] except the nesting limit. For documents
/// derived from changes, such as the state dump, which nest a change's values a few levels
/// deeper than the change did; their depth stays bounded by that of the changes.
pub fn to_canonical_unbounded(value: &Value) -> Result<Vec<u8>, CanonicalError> {
    let mut out = Vec::with_capacity(256);
    write_value(value, &mut out, 1, usize::MAX)?;
    Ok(out)
}

/// Serializes a value to canonical JSON text.
pub fn to_canonical_string(value: &Value) -> Result<String, CanonicalError> {
    let bytes = to_canonical(value)?;
    // The serializer only writes UTF-8: string contents come from `&str`, the rest is ASCII.
    Ok(String::from_utf8(bytes).expect("canonical JSON is UTF-8"))
}

fn write_value(
    value: &Value,
    out: &mut Vec<u8>,
    depth: usize,
    max_depth: usize,
) -> Result<(), CanonicalError> {
    match value {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(true) => out.extend_from_slice(b"true"),
        Value::Bool(false) => out.extend_from_slice(b"false"),
        Value::Number(n) => write_number(n, out)?,
        Value::String(s) => write_string(s, out),
        Value::Array(items) => {
            if depth > max_depth {
                return Err(CanonicalError::Depth);
            }
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_value(item, out, depth + 1, max_depth)?;
            }
            out.push(b']');
        }
        Value::Object(map) => {
            if depth > max_depth {
                return Err(CanonicalError::Depth);
            }
            write_object(map, out, depth, max_depth)?;
        }
    }
    Ok(())
}

fn write_object(
    map: &Map<String, Value>,
    out: &mut Vec<u8>,
    depth: usize,
    max_depth: usize,
) -> Result<(), CanonicalError> {
    let mut keys: Vec<&String> = map.keys().collect();
    if let Some(bad) = keys.iter().find(|k| !k.is_ascii()) {
        return Err(CanonicalError::NonAsciiKey((*bad).clone()));
    }
    // ASCII keys: byte order equals RFC 8785's UTF-16 order (format.md 4.1).
    if !keys.is_sorted_by(|a, b| a.as_bytes() <= b.as_bytes()) {
        keys.sort_unstable_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    }
    out.push(b'{');
    for (i, key) in keys.into_iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        write_string(key, out);
        out.push(b':');
        write_value(&map[key.as_str()], out, depth + 1, max_depth)?;
    }
    out.push(b'}');
    Ok(())
}

fn write_number(n: &Number, out: &mut Vec<u8>) -> Result<(), CanonicalError> {
    if let Some(i) = n.as_i64() {
        if !(-MAX_SAFE_INT..=MAX_SAFE_INT).contains(&i) {
            return Err(CanonicalError::IntegerRange);
        }
        out.extend_from_slice(i.to_string().as_bytes());
        Ok(())
    } else if n.as_u64().is_some() {
        Err(CanonicalError::IntegerRange)
    } else {
        Err(CanonicalError::Float)
    }
}

/// Appends the canonical JSON of a string (quoted and escaped) to `out`.
pub fn write_json_string(s: &str, out: &mut Vec<u8>) {
    write_string(s, out);
}

fn write_string(s: &str, out: &mut Vec<u8>) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push(b'"');
    let bytes = s.as_bytes();
    let mut start = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let escape: &[u8] = match b {
            b'"' => b"\\\"",
            b'\\' => b"\\\\",
            0x08 => b"\\b",
            b'\t' => b"\\t",
            b'\n' => b"\\n",
            0x0c => b"\\f",
            b'\r' => b"\\r",
            0x00..=0x1f => b"",
            _ => continue,
        };
        out.extend_from_slice(&bytes[start..i]);
        if escape.is_empty() {
            out.extend_from_slice(b"\\u00");
            out.push(HEX[(b >> 4) as usize]);
            out.push(HEX[(b & 0x0f) as usize]);
        } else {
            out.extend_from_slice(escape);
        }
        start = i + 1;
    }
    out.extend_from_slice(&bytes[start..]);
    out.push(b'"');
}

// -------------------------------------------------------------------- parser

/// Parses bytes strictly: RFC 8259 JSON that only uses values canonical JSON can represent.
/// Insignificant whitespace, escapes and any key order are accepted; a document is canonical
/// when [`to_canonical`] of the result reproduces it byte for byte.
pub fn parse(bytes: &[u8]) -> Result<Value, CanonicalError> {
    let text = std::str::from_utf8(bytes).map_err(|e| CanonicalError::Encoding(e.to_string()))?;
    let mut p = Parser {
        s: text,
        b: text.as_bytes(),
        i: 0,
    };
    p.ws();
    let value = p.value(1)?;
    p.ws();
    if p.i != p.b.len() {
        return Err(p.syntax("trailing data"));
    }
    Ok(value)
}

/// Parses the bytes of a change file, which must be canonical JSON followed by exactly one line
/// feed (format.md 4.3). Returns the value and the canonical bytes (without the line feed).
pub fn parse_file_bytes(bytes: &[u8]) -> Result<(Value, &[u8]), CanonicalError> {
    let value = parse(bytes)?;
    let canonical = to_canonical(&value)?;
    match bytes.split_last() {
        Some((b'\n', body)) if body == canonical.as_slice() => Ok((value, body)),
        _ if bytes == canonical.as_slice() => Err(CanonicalError::MissingFinalNewline),
        _ => Err(CanonicalError::NotCanonical),
    }
}

struct Parser<'a> {
    s: &'a str,
    b: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn syntax(&self, what: &str) -> CanonicalError {
        CanonicalError::Syntax(format!("{what} at offset {}", self.i))
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, CanonicalError> {
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => self.string().map(Value::String),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => {
                for (lit, value) in [
                    ("true", Value::Bool(true)),
                    ("false", Value::Bool(false)),
                    ("null", Value::Null),
                ] {
                    if self.b[self.i..].starts_with(lit.as_bytes()) {
                        self.i += lit.len();
                        return Ok(value);
                    }
                }
                Err(self.syntax("unexpected character"))
            }
            None => Err(self.syntax("unexpected end")),
        }
    }

    fn object(&mut self, depth: usize) -> Result<Value, CanonicalError> {
        if depth > MAX_DEPTH {
            return Err(CanonicalError::Depth);
        }
        self.i += 1;
        let mut map = Map::new();
        self.ws();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok(Value::Object(map));
        }
        loop {
            self.ws();
            if self.peek() != Some(b'"') {
                return Err(self.syntax("expected a string key"));
            }
            let key = self.string()?;
            if !key.is_ascii() {
                return Err(CanonicalError::NonAsciiKey(key));
            }
            if map.contains_key(&key) {
                return Err(CanonicalError::DuplicateKey(key));
            }
            self.ws();
            if self.peek() != Some(b':') {
                return Err(self.syntax("expected ':'"));
            }
            self.i += 1;
            self.ws();
            let value = self.value(depth + 1)?;
            map.insert(key, value);
            self.ws();
            match self.peek() {
                Some(b'}') => {
                    self.i += 1;
                    return Ok(Value::Object(map));
                }
                Some(b',') => self.i += 1,
                _ => return Err(self.syntax("expected ',' or '}'")),
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Value, CanonicalError> {
        if depth > MAX_DEPTH {
            return Err(CanonicalError::Depth);
        }
        self.i += 1;
        let mut items = Vec::new();
        self.ws();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(Value::Array(items));
        }
        loop {
            self.ws();
            items.push(self.value(depth + 1)?);
            self.ws();
            match self.peek() {
                Some(b']') => {
                    self.i += 1;
                    return Ok(Value::Array(items));
                }
                Some(b',') => self.i += 1,
                _ => return Err(self.syntax("expected ',' or ']'")),
            }
        }
    }

    fn string(&mut self) -> Result<String, CanonicalError> {
        self.i += 1; // the opening quote
        let mut out = String::new();
        loop {
            let start = self.i;
            while let Some(c) = self.peek() {
                if c == b'"' || c == b'\\' || c < 0x20 {
                    break;
                }
                self.i += 1;
            }
            // The run ends at an ASCII byte or at the end, so it is a whole UTF-8 slice.
            out.push_str(&self.s[start..self.i]);
            match self.peek() {
                None => return Err(self.syntax("unterminated string")),
                Some(b'"') => {
                    self.i += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.i += 1;
                    let simple = match self.peek() {
                        Some(b'"') => Some('"'),
                        Some(b'\\') => Some('\\'),
                        Some(b'/') => Some('/'),
                        Some(b'b') => Some('\u{8}'),
                        Some(b'f') => Some('\u{c}'),
                        Some(b'n') => Some('\n'),
                        Some(b'r') => Some('\r'),
                        Some(b't') => Some('\t'),
                        Some(b'u') => None,
                        _ => return Err(self.syntax("bad escape")),
                    };
                    match simple {
                        Some(c) => {
                            out.push(c);
                            self.i += 1;
                        }
                        None => out.push(self.unicode_escape()?),
                    }
                }
                Some(_) => return Err(self.syntax("raw control character in string")),
            }
        }
    }

    /// Four hex digits after the `u` at `self.i`; moves past them.
    fn hex4(&mut self) -> Result<u32, CanonicalError> {
        let digits = self
            .b
            .get(self.i + 1..self.i + 5)
            .filter(|h| h.iter().all(u8::is_ascii_hexdigit))
            .ok_or_else(|| self.syntax("bad \\u escape"))?;
        let mut cp = 0;
        for &d in digits {
            cp = cp * 16 + (d as char).to_digit(16).expect("a hex digit");
        }
        self.i += 5;
        Ok(cp)
    }

    fn unicode_escape(&mut self) -> Result<char, CanonicalError> {
        let lone = || CanonicalError::Encoding("lone surrogate escape".into());
        let cp = self.hex4()?;
        if (0xD800..=0xDBFF).contains(&cp) {
            if self.b[self.i..].starts_with(b"\\u") {
                self.i += 1;
                let lo = self.hex4()?;
                if (0xDC00..=0xDFFF).contains(&lo) {
                    let c = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                    return char::from_u32(c).ok_or_else(lone);
                }
            }
            return Err(lone());
        }
        char::from_u32(cp).ok_or_else(lone)
    }

    fn number(&mut self) -> Result<Value, CanonicalError> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        match self.peek() {
            Some(b'0') => self.i += 1,
            Some(b'1'..=b'9') => self.digits(),
            _ => return Err(self.syntax("bad number")),
        }
        let mut float = false;
        if self.peek() == Some(b'.') {
            self.i += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.syntax("bad fraction"));
            }
            self.digits();
            float = true;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.syntax("bad exponent"));
            }
            self.digits();
            float = true;
        }
        if float {
            return Err(CanonicalError::Float);
        }
        let token = &self.s[start..self.i];
        if token == "-0" {
            return Err(CanonicalError::NegativeZero);
        }
        // 2^53 − 1 has 16 digits, and there are no leading zeros.
        let digits = token.trim_start_matches('-').len();
        let n: i64 = if digits <= 16 {
            token.parse().map_err(|_| CanonicalError::IntegerRange)?
        } else {
            return Err(CanonicalError::IntegerRange);
        };
        if !(-MAX_SAFE_INT..=MAX_SAFE_INT).contains(&n) {
            return Err(CanonicalError::IntegerRange);
        }
        Ok(Value::Number(n.into()))
    }

    fn digits(&mut self) {
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.i += 1;
        }
    }
}

// ----------------------------------------------------------------- hashing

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
        let parsed = parse(b" {\"b\" : 1 ,\n\"a\":[true , null,\"x\"]}\r\n").unwrap();
        assert_eq!(parsed, v);
    }

    #[test]
    fn escapes_like_rfc_8785() {
        let v = json!("q\"b\\\u{8}\u{c}\n\r\t\u{1}\u{1f}\u{7f}é€😀");
        let out = to_canonical_string(&v).unwrap();
        assert_eq!(out, "\"q\\\"b\\\\\\b\\f\\n\\r\\t\\u0001\\u001f\u{7f}é€😀\"");
        assert_eq!(parse(out.as_bytes()).unwrap(), v);
    }

    #[test]
    fn rejects_floats_big_ints_and_non_ascii_keys() {
        assert_eq!(check_value(&json!(1.5)), Err(CanonicalError::Float));
        assert_eq!(
            check_value(&json!(9_007_199_254_740_992_i64)),
            Err(CanonicalError::IntegerRange)
        );
        assert_eq!(
            check_value(&json!(u64::MAX)),
            Err(CanonicalError::IntegerRange)
        );
        assert!(check_value(&json!(-9_007_199_254_740_991_i64)).is_ok());
        assert_eq!(
            check_value(&json!({"é": 1})),
            Err(CanonicalError::NonAsciiKey("é".into()))
        );
    }

    #[test]
    fn parser_error_codes() {
        let code = |s: &[u8]| parse(s).unwrap_err().code();
        assert_eq!(code(b"\"\xc3\x28\""), "encoding");
        assert_eq!(code(b"\"\\ud800\""), "encoding");
        assert_eq!(code(b"\"\\ud800\\u0041\""), "encoding");
        assert_eq!(code(b"\"\\ud800\\u00e\""), "syntax");
        assert_eq!(code(b""), "syntax");
        assert_eq!(code(b"[1,]"), "syntax");
        assert_eq!(code(b"01"), "syntax");
        assert_eq!(code(b"{\"a\":1,\"\\u0061\":2}"), "duplicate_key");
        assert_eq!(code(b"{\"\\u00e9\":1}"), "key");
        assert_eq!(code(b"1.0"), "number");
        assert_eq!(code(b"-0"), "number");
        assert_eq!(code(b"12345678901234567890"), "number");
        let deep = format!("{}{}", "[".repeat(65), "]".repeat(65));
        assert_eq!(code(deep.as_bytes()), "depth");
        let ok = format!("{}1{}", "[".repeat(64), "]".repeat(64));
        assert!(parse(ok.as_bytes()).is_ok());
        assert!(to_canonical(&parse(ok.as_bytes()).unwrap()).is_ok());
    }

    #[test]
    fn unbounded_serialization_differs_only_in_depth() {
        let mut deep = json!({"b": 1, "a": "x"});
        for _ in 0..70 {
            deep = json!([deep]);
        }
        assert_eq!(to_canonical(&deep), Err(CanonicalError::Depth));
        let text = String::from_utf8(to_canonical_unbounded(&deep).unwrap()).unwrap();
        assert_eq!(
            text,
            format!(
                "{}{{\"a\":\"x\",\"b\":1}}{}",
                "[".repeat(70),
                "]".repeat(70)
            )
        );
        assert_eq!(
            to_canonical_unbounded(&json!([1.5])),
            Err(CanonicalError::Float)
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
        assert_eq!(
            parse_file_bytes(b"{\"a\":1,\"a\":2}\n"),
            Err(CanonicalError::DuplicateKey("a".into()))
        );
        assert_eq!(
            parse_file_bytes(b"{\"a\":1}\n\n"),
            Err(CanonicalError::NotCanonical)
        );
        assert!(matches!(
            parse_file_bytes(b"{\"a\":\n"),
            Err(CanonicalError::Syntax(_))
        ));
    }

    #[test]
    fn change_id_is_32_hex_chars_of_sha256() {
        // SHA-256("") = e3b0c442 98fc1c14 9afbf4c8 996fb924 ...
        assert_eq!(change_id(b"").as_str(), "e3b0c44298fc1c149afbf4c8996fb924");
    }
}
