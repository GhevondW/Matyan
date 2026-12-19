---
id: T-0004
title: Record the Rust decision and choose the toolchain and license
status: done
milestone: P1
depends_on: [T-0002, T-0003]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Open questions 1 and 12. The human chose Rust (see `docs/architecture/clarifications.md`, 2026-12-20). Record that decision as an ADR, choose the crates and the build setup for a single static binary on Linux, macOS and Windows, and confirm the license.

## Acceptance criteria
- [x] A proposed ADR records Rust as the language: context, the options that were open (Go, Rust), the decision and its consequences.
- [x] Crates are chosen, each with the reason it is needed: the SQLite binding, the MCP SDK, JSON and TOML, property testing, CLI parsing, and whether a git library is used for local reads or the `git` CLI does everything.
- [x] Build and release: Rust edition and minimum supported version; targets for Linux, macOS and Windows; how SQLite's C code is compiled for each (native CI runners or cross-compiling, musl for static Linux binaries); binary size.
- [x] MIT (already in the repo), Apache-2.0, and the Rust ecosystem's common dual "MIT OR Apache-2.0" compared (patent grant, ecosystem norms, friction for contributors), written as a proposed ADR.
- [x] The language and toolchain section of `docs/architecture/ARCHITECTURE.md` is written.

## Notes
The language was decided by the human on 2026-12-20; don't reopen the Go-or-Rust question. A spike, such as building a SQLite and MCP hello-world on all three OSes, needs the human's approval first.

## Handoff
Done under the fast track (the human's instruction, 2026-12-20, see `docs/architecture/clarifications.md`): the decisions are ADRs in `docs/adr/` and the details are in `docs/spec/`. The Phase 1 gate was waived by the human. Covered by ADR-0001, ADR-0002, ADR-0019.
