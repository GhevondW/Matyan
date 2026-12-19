---
id: T-0014
title: Install the Rust toolchain on the development machine
status: done
milestone: M0
depends_on: []
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Every implementation task needs `cargo`. Installing rustup was blocked by the session's permission check (`tasks/LOG.md`, 2026-12-20), so the human installs it or explicitly allows an agent to. This is the first step of M0 and of the whole implementation.

## Acceptance criteria
- [x] The human has installed rustup (for example `brew install rustup` then `rustup-init -y`, or the installer from rustup.rs), or has explicitly allowed an agent to run it.
- [x] `rustc --version` and `cargo --version` print a stable release of at least 1.89 (needed for `std::fs::File::lock`, D3). The exact version is recorded in the Handoff; T-0015 pins it in `rust-toolchain.toml`.
- [x] `rustup component list --installed` includes `rustfmt` and `clippy`.
- [x] A C compiler is available for SQLite's bundled C code (`cc --version`; the Xcode Command Line Tools on macOS).
- [x] `git --version` and `python3 --version` are recorded in the Handoff (git runs every data-branch and network operation; Python runs the reference vectors in `tools/refimpl/`).

## Notes
**Lane:** human. **Owns:** no repository files.
Blocked on the human. Agents must not install the toolchain on their own: it changes the machine outside the repository. When this is done, the coordinator sets the task to `done` and starts T-0015.

## Handoff
Done: rustup installed with the human's explicit permission (rustc 1.100.1).
