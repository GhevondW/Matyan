---
id: T-0009
title: Design repo connection, the manifest and trust
status: todo
milestone: P1
depends_on: [T-0002, T-0003]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Open question 8. Decide the manifest's name and format, and how both data locations work (a separate data repo, and an orphan branch of the code repo in a hidden worktree), along with pointer mode and the trust prompt.

## Acceptance criteria
- [ ] Manifest: file name, format (TOML or alternatives), exact keys, and discovery by walking up from the current directory.
- [ ] Orphan-branch mode: how the branch is created, where the hidden worktree lives, and how it stays out of the code history, PRs, `git status` and IDE indexing; what happens on a fresh clone.
- [ ] Separate data repo and pointer mode: how a code repo points to a data repo and path; one daemon serving many repos and projects.
- [ ] Trust: when the user is asked to confirm a repo, what is stored to remember the answer, and what agent-facing content (manifest, project context) is held back until then.
- [ ] Proposed ADR(s); the connection section of `docs/architecture/ARCHITECTURE.md` is written.
- [ ] Any challenge to a brief decision in this area is stated with reasons.

## Notes

## Handoff
Not started.
