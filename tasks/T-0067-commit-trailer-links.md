---
id: T-0067
title: Commit-trailer links with link scan
status: todo
milestone: M4
depends_on: [T-0060]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Code linking (brief section 4): a `Ticket: mt-7f3k9` trailer in a code commit links the commit to the ticket.

## Acceptance criteria
- [ ] `log.rs`: list the code repo's commits since a given commit with their `Ticket:` trailers, using git's own trailer parsing (not a regex over the message), in one git process.
- [ ] `links.rs`: map trailer values to tickets (full IDs, unique prefixes, aliases from the M5 import); add `commit:<sha>` links (format.md section 7) once, so a second scan adds nothing; remember the last scanned commit per code worktree in the state directory; warn about unknown tickets.
- [ ] `matyan link scan` per `docs/spec/cli.md`.
- [ ] Tests: `crates/matyan-git/tests/log.rs` and `crates/matyan-engine/tests/links.rs`: several trailers in one commit; a `Ticket:` line in the body but outside the trailer block is ignored; an unknown ticket; a second scan; data-branch commits are never scanned.
- [ ] `scripts/check.sh` passes.

## Notes
**Lane:** workflow-g.
**Owns:** `crates/matyan-git/src/log.rs`, `tests/log.rs`; `crates/matyan-engine/src/links.rs`, `tests/links.rs`; `crates/matyan-cli/src/cmd/link.rs`.

## Handoff
Not started.
