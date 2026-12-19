---
id: T-0002
title: Ask the Phase 1 clarifying questions and record the answers
status: done
milestone: P1
depends_on: [T-0001]
created: 2026-12-20
updated: 2026-12-20
---
## Goal
Settle what the brief leaves open about requirements and preferences before designing anything. Ask in one batch, so the human answers once.

## Acceptance criteria
- [x] The questions are asked in one batch, each with options and a recommendation. Follow-ups only where an answer opens a new question.
- [x] The batch confirms how R1 and R2 in `docs/architecture/clarifications.md` were read, in particular whether sync may stop on a conflict or always merges and flags.
- [x] The answers are recorded, with dates, in `docs/architecture/clarifications.md`.
- [x] Any answer that contradicts the brief is flagged; the brief is edited only with the human's approval.

## Notes
Some of the 12 open questions in section 5 of the brief are partly preferences (language, license, UI). They can be asked here for a first signal; the decision itself is still written up as an ADR by its topic task.

## Handoff
Superseded by the fast track: the human answered the Gate 0 questions and asked Claude to make the design calls. Answers are in `docs/architecture/clarifications.md`; open questions are in the Unresolved list of `docs/architecture/ARCHITECTURE.md`.
