# JSON Schemas for Matyan format version 1

JSON Schema draft 2020-12 for the manifest and for change files (`../format.md`).

| File | Describes |
|---|---|
| `manifest.schema.json` | The data of `.matyan.toml` (section 2), as JSON: TOML tables map to objects |
| `change.schema.json` | The object inside a change file (section 4.2); its `ops` items refer to the op schemas |
| `ops/<t>.schema.json` | One op type each: `create`, `set`, `add`, `remove`, `desc`, `note`, `claim`, `release`, `resolve`, `ask`, `answer`, `config` (section 7) |
| `defs.schema.json` | Shared definitions: names, IDs, HLC text, actor text, labels, links |

`$ref`s are relative file paths (`ops/set.schema.json`, `../defs.schema.json#/$defs/name`). The schemas have no `$id`: load them from their files, so each file's path is its base URI. Unknown keys are allowed everywhere, as section 4.2 and 7 require.

`python3 -I tools/refimpl/vectors.py verify` checks the schemas against every vector: every valid change must pass, and every invalid vector marked `"json_schema": true` must fail (see `../testvectors/README.md`).

## What the schemas cannot express

A change that passes `change.schema.json` can still be invalid. Validation (section 4.3) also needs these checks, which JSON Schema can't express:

- **The file:** the bytes are exactly the canonical JSON of the object plus one LF (section 4.1); the change ID in the name is the SHA-256 of those bytes; the path is `ops/<YYYY-MM>/` and the month, the name's timestamp and the name's counter match `hlc`.
- **Numbers:** JSON Schema's `integer` accepts `1.0`; canonical JSON forbids fractions, exponents, `-0` and integers outside ±(2^53 − 1).
- **Nesting depth:** at most 64 levels of arrays and objects.
- **Byte lengths:** `desc.text` and `note.body` are at most 65,536 UTF-8 bytes, `ask.question` and `answer.text` at most 4,096. `maxLength` counts characters, so the schemas give it only as an upper bound.
- **HLC values:** the pattern can't reject dates that don't exist (`2026-02-30`) or counters above 4,294,967,295.
- **`seen`:** the writer's own replica must not appear; every value must be less than the change's own `hlc`; and section 6's rule on which replicas the vector must contain can't be checked from one file at all.
- **Within one change:** at most one `create` and one `desc` per ticket.
- **Config:** the names in `statuses` are unique.

`version 2` and later changes are refused by `"v": {"const": 1}`; a validator reports them as `unsupported_version`, not as a schema error.

## Regex flavor

Patterns are ECMA-262 regular expressions, anchored with `^…$`. Character counts use `minLength`/`maxLength` (code points), except in `link`, whose `{1,200}` counts the target's characters and assumes code-point semantics (the `u` flag). Whitespace means Unicode `White_Space`, written as an explicit class, because `\s` differs between regex engines. The `branch:` pattern of the manifest approximates `git check-ref-format`: clients should still ask git.
