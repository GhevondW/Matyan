---
id: T-0031
title: Global config and the trust store
status: done
milestone: M1
depends_on: [T-0030]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
The machine-wide Matyan home (`~/.matyan/` or `MATYAN_HOME`), its `config.toml` (machine and human names, used in every actor) and the trust store that decides whether a project's manifest and agent context are trusted (D17).

## Acceptance criteria
- [x] `home.rs`: find the home directory on Linux, macOS and Windows, with the `MATYAN_HOME` override; read `config.toml` with defaults (machine from the host name, human from the OS user name), each cleaned to the actor-name rules of format.md 4.2; write a default file when asked (for `matyan init`).
- [x] `trust.rs`: `trusted.toml` keyed as `docs/spec/runtime.md` says; `is_trusted`, `trust`, `untrust`; rewrites go through `atomic::replace`.
- [x] `crates/matyan-store/tests/home_trust.rs`: the override; defaults when the files are missing; host names such as `Some-MacBook-Pro.local` and names with spaces, `/` or `#` become valid actor names; trust round trip; a changed manifest is untrusted again if the key covers what changed.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** store-c. **Owns:** `crates/matyan-store/src/home.rs`, `src/trust.rs`, `tests/home_trust.rs`.
**Dependencies:** `toml`, the host-name crate chosen by T-0015.
**Read:** D11, D17; `docs/spec/runtime.md`.

## Handoff
Done in merge 38a85d3 (matyan-store, 62 tests): manifest and discovery, five-part locations per runtime.md section 2, replica ID, config, trust, locks with owner records and timeouts, change-file scan, validation and atomic writes.
