---
id: T-0018
title: Canonical JSON and content hashes
status: done
milestone: M1
depends_on: [T-0017]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The byte-exact layer under everything: canonical JSON (format.md section 4.1), the change ID (4.3) and the conflict ID (8.7). Two implementations agree on which files are valid only if this layer agrees to the byte.

## Acceptance criteria
- [x] `canonical::parse(&[u8])` reads JSON into a value type that holds only integers within ±(2^53 − 1), strings, booleans, null, arrays and objects. It rejects floats, exponents, out-of-range integers, a byte-order mark, invalid UTF-8 and lone surrogates.
- [x] `canonical::to_bytes(&value)` writes section 4.1 exactly: keys sorted by bytes, no whitespace, the escapes of 4.1 with lowercase `\u00xx`, every other character literal. The serializer is the crate's own code; it does not rely on another library's escaping.
- [x] `canonical::check_file(&[u8])` holds exactly when the bytes equal `to_bytes(parse(bytes))` followed by one `\n`. Duplicate keys, `-0`, leading zeros, `\/` and unneeded escapes such as `\u0041` all fail it.
- [x] `hash::change_id(bytes)` (lowercase hex of the first 16 bytes of SHA-256 over the canonical bytes without the final line feed), `hash::conflict_id(kind, ticket, field, candidates)` (`cf-` and 12 hex over the canonical JSON of the 4-element array of 8.7), and `hash::sha256_hex` (used by views).
- [x] Unit tests: each of U+0000 to U+001F, `"`, `\`, U+007F, U+2028 and a non-BMP character; key order of `"B"`, `"a"`, `"aa"`, `"a_b"`; ±(2^53 − 1) accepted and ±2^53 rejected; `1.0`, `1e3`, `-0` and `01` rejected; the example change of section 4.2, with sorted keys, gives the change ID the test vectors give for it.
- [x] Proptest: for random values, `parse(to_bytes(v)) == v`, and serializing again gives the same bytes.
- [x] The cases in `docs/spec/testvectors/canonical/` and `docs/spec/testvectors/change-id/` pass in a direct test (T-0027 runs the full set).
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** core-a. **Owns:** `crates/matyan-core/src/canonical.rs`, `crates/matyan-core/src/hash.rs` (unit tests inline).
**Dependencies:** `serde_json` (parsing only, if wanted), `sha2`, dev `proptest`; nothing new.
**Read:** format.md 4.1, 4.3, 8.7; `tools/refimpl/matyan_ref/canonical.py`.

## Handoff
Done in merge 8e73091 (matyan-core): canonical JSON, HLC, model and validation aligned with the vectors; the fold, merge3, causality, queries and state dump ported from tools/refimpl. Every golden vector passes; 512 property-test histories; byte-identical dumps against the reference on 400 histories.
