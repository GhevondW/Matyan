---
id: ADR-0010
title: The manifest is .matyan.toml, found by walking up
status: accepted
date: 2026-12-20
tasks: [T-0009]
supersedes: []
superseded_by:
---
## Context
Open question 8: the manifest's name and format. The brief wants it tiny (format version, project ID, ID prefix, data location), at the repo root, found by walking up from the current directory the way git finds `.git`, and able to point a code repo to a separate data repo (pointer mode). The brief's suggested name, `.matyan.toml`, was left open.

## Options
### A. `.matyan.toml` (TOML, hidden file)
Pros: TOML is the Rust norm (`Cargo.toml`), allows comments, and is easy to edit by hand; a dotfile keeps the repo root tidy and is still committed. Cons: hidden from a plain `ls`.

### B. `matyan.toml` (visible)
Pros: easy to discover. Cons: one more visible file at the root of every connected repo.

### C. `.matyan.json`
Pros: no TOML parser, since JSON is already a dependency. Cons: no comments; worse for hand editing.

### D. YAML
Cons: indentation pitfalls and a larger parser, for four keys.

## Decision
A, as specified in format.md section 2:
- Keys: `matyan` (the manifest version, 1), `project`, `prefix`, `data`. Unknown keys are ignored and kept when a client rewrites the file.
- `data` is one of:
  - `branch:<name>`: an orphan branch of this repo, default `matyan-data`;
  - `repo:<git-url>#<path>`: a directory in a separate data repo; this is pointer mode;
  - `dir:<path>`: a plain directory with no sync, for tests and local use.
- Discovery walks up from the current directory, and the nearest manifest wins. `MATYAN_MANIFEST` overrides the search.
- `matyan init` writes the manifest.

Decided by Claude under the human's fast-track delegation (2026-12-20), and accepted by the human on 2026-12-20 ("approve nex steps continue"; [clarifications.md](../architecture/clarifications.md)).

## Consequences
- Easier: one small file tells a client everything it needs to find the data; all three locations share one project format.
- The manifest is committed on code branches. Two branches can carry different manifests. v1 supports one data branch per repository, and a client whose manifest names a different project or location than the repo's index fails and names both (runtime.md section 3).
- A manifest written by someone else can point at any URL and comes with agent-facing context, so it is untrusted until confirmed ([ADR-0017](0017-trust.md)).
- For `repo:` values, the URL is everything before the last `#` (format.md section 2).
- Follow-up: a JSON Schema for the manifest.
