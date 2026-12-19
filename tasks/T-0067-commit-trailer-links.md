---
id: T-0067
title: Commit-trailer links with link scan
status: done
milestone: M4
depends_on: [T-0060]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Code linking (brief section 4): a `Ticket: mt-7f3k9` trailer in a code commit links the commit to the ticket.

## Acceptance criteria
- [x] `log.rs`: list the code repo's commits since a given commit with their `Ticket:` trailers, using git's own trailer parsing (not a regex over the message), in one git process.
- [x] `links.rs`: map trailer values to tickets (full IDs, unique prefixes, aliases from the M5 import); add `commit:<sha>` links (format.md section 7) once, so a second scan adds nothing; remember the last scanned commit per code worktree in the state directory; warn about unknown tickets.
- [x] `matyan link scan` per `docs/spec/cli.md`.
- [x] Tests: `crates/matyan-git/tests/log.rs` and `crates/matyan-engine/tests/links.rs`: several trailers in one commit; a `Ticket:` line in the body but outside the trailer block is ignored; an unknown ticket; a second scan; data-branch commits are never scanned.
- [x] `scripts/check.sh` passes.

## Notes
**Lane:** workflow-g.
**Owns:** `crates/matyan-git/src/log.rs`, `tests/log.rs`; `crates/matyan-engine/src/links.rs`, `tests/links.rs`; `crates/matyan-cli/src/cmd/link.rs`.

## Handoff
Done in merge 1111a74 (links, import, M4 workflow tests): link scan, 53 CLI-level workflow tests as an agent, three engine bug fixes; demo/m4.sh.
