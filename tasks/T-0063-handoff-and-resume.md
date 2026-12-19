---
id: T-0063
title: Handoff and resume across sessions
status: done
milestone: M4
depends_on: [T-0060]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Agent work survives sessions and context compactions (brief section 1): a handoff says where the work stands, and `resume` gives a new session everything it needs in one small response.

## Acceptance criteria
- [x] `resume` without a ticket finds what this agent (same machine and name, any session) claimed or handed off most recently; with a ticket it returns the full bundle of `docs/spec/mcp.md` (the ticket, the latest handoff, notes since, claim state, open asks and answers, and the project context only when trusted).
- [x] `resume` takes back a claim held by an earlier session of this agent (an informed takeover, format.md 8.6) as mcp.md describes, so the next session continues without a manual takeover.
- [x] `matyan handoff`, `matyan resume` and `matyan prime` per `docs/spec/cli.md`; `prime` stays within its character limit, writes nothing, and derives the session from a hook's `session_id` as cli.md says.
- [x] Tests: `crates/matyan-engine/tests/handoff.rs` and `crates/matyan-mcp/tests/resume.rs`: a handoff in one session and a resume in another return the same facts; the claim of an earlier session is taken back; the resume examples of mcp.md are reproduced byte for byte and stay within their token budget; `crates/matyan-cli/tests/cli_prime.rs` checks `prime` output, its size cap and `--hook`.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** workflow-c.
**Owns:** `crates/matyan-engine/tests/handoff.rs`; `crates/matyan-mcp/tests/resume.rs`; `crates/matyan-cli/src/cmd/handoff.rs`, `src/cmd/resume.rs`, `src/cmd/prime.rs`, `tests/cli_prime.rs`; edits `crates/matyan-engine/src/handoff.rs`, `crates/matyan-mcp/src/tools/handoff.rs` and `src/tools/resume.rs`.
Uses the claim API of T-0048 without changing `claims.rs` (T-0062 edits it in the same wave).

## Handoff
Done in merge 1111a74 (links, import, M4 workflow tests): link scan, 53 CLI-level workflow tests as an agent, three engine bug fixes; demo/m4.sh.
