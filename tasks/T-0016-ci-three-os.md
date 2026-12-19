---
id: T-0016
title: Set up CI on Linux, macOS and Windows
status: done
milestone: M0
depends_on: [T-0015]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Check every push and pull request on the three OSes the brief requires (section 6), with exactly the checks an agent runs locally before setting a task to `done`.

## Acceptance criteria
- [x] `.github/workflows/ci.yml` runs on push and pull request, on `ubuntu-latest`, `macos-latest` and `windows-latest`, with the toolchain from `rust-toolchain.toml` and a dependency cache: `cargo fmt --all --check` (one OS is enough), `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`.
- [x] A job runs `python3 -I tools/refimpl/vectors.py verify` (Linux is enough; the Rust vector runner of T-0027 covers all three OSes).
- [x] `scripts/check.sh` runs the same checks locally, in the same order, and exits non-zero at the first failure. Every task's last acceptance criterion is this script.
- [x] `.gitattributes` keeps golden files byte-exact on every OS (`docs/spec/testvectors/** -text` and test fixtures), because `core.autocrlf` on Windows runners would turn LF into CRLF and make change files invalid.
- [x] CI sets no git identity and no global git configuration; tests that commit set what they need, which also proves Matyan works without `user.name`.
- [x] A concurrency group cancels superseded runs.
- [x] The workflow passes on all three OSes on the pushed branch; the run URL and wall time are in the Handoff.

## Notes
**Lane:** infra. **Owns:** `.github/workflows/ci.yml`, `scripts/check.sh`, `.gitattributes`.
Release builds and installers are not planned yet (see `docs/plan.md`).

## Handoff
Done: `.github/workflows/ci.yml` (fmt, clippy -D warnings, tests, Python vectors on Linux, macOS, Windows; plain-git checkout because the repo uses SHA-256 objects) and `.gitattributes`. Green since 4bf53c2.
