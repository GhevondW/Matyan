---
id: ADR-0002
title: Keep the MIT license
status: accepted
date: 2026-12-20
tasks: [T-0004]
supersedes: []
superseded_by:
---
## Context
Open question 12 in the brief: MIT or Apache-2.0. The repo already has an MIT `LICENSE`, chosen by the human when creating it. Most Rust projects use the dual license "MIT OR Apache-2.0". Matyan is open source, ships as an application binary, and has one maintainer so far.

## Options
### A. MIT only (current)
Pros: already in place; short and widely understood; compatible with GPL-2.0 and almost every other license. Cons: no explicit patent grant.

### B. Apache-2.0 only
Pros: an explicit patent grant, which ends for anyone who sues over patents; clear terms for contributions. Cons: longer; NOTICE-file obligations for redistributors; not compatible with GPL-2.0-only code.

### C. Dual "MIT OR Apache-2.0"
Pros: the Rust norm (the compiler and most crates); users pick the license they prefer; code moves freely into and out of other Rust crates. Cons: two license files; a little more to explain.

## Decision
A: keep MIT. The human chose it, and changing legal terms is the human's call, not a design detail. The main reason to switch would be the patent grant, which matters most once outside contributors, especially companies, take part. Matyan is a binary, not a library that other crates vendor, so the ecosystem norm weighs less.

Decided by Claude under the human's fast-track delegation (2026-12-20), and accepted by the human on 2026-12-20 ("approve nex steps continue"; [clarifications.md](../architecture/clarifications.md)).

## Consequences
- Nothing changes in the repo. Every crate sets `license = "MIT"`.
- Every dependency must have a license compatible with MIT. The crates in [ADR-0001](0001-rust-and-toolchain.md) are MIT and/or Apache-2.0, and SQLite is in the public domain. A license check in CI (for example `cargo deny`) can enforce this.
- Relicensing needs the consent of every contributor. If the human wants the dual license, the cheapest time to switch is before the first outside contribution.
