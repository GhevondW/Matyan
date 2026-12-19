# Matyan

Agent-first ticket tracker that stores its data in git. **Source of truth: [docs/BRIEF.md](docs/BRIEF.md).** Read it at the start of a session unless it is already in your context.

## Current phase

**Fast track, Phase 4: implementation** (the human's instruction, 2026-12-20). Gate 0 is approved; Phases 1–3 were compressed into `docs/spec/`, `docs/adr/` and `docs/plan.md`. M0 and M1 are done (`demo/m0.sh`, `demo/m1.sh`); M2 (MCP), M3 (sync), M4 (agent workflow), M5 (import, dogfood) and M6 (TUI) are in progress with parallel agents. Milestone checkpoints still apply: tests pass, a demo script, a summary.

Phases: 0 Bootstrap → 1 Architecture → 2 Spec → 3 Plan → 4 Implement (milestones M1–M6).

## Standing permissions (granted by the human, 2026-12-20)

- Commit and push without asking. Still ask before anything destructive: force-push, rewriting history, deleting branches.
- Design calls in the fast track, including the human UI, are delegated to Claude. Record each one as an ADR.
- Where these permissions conflict with the working rules below, the permissions win.

## Session routine

- **Start:** read the newest entry of `tasks/LOG.md`, then `tasks/BOARD.md`, then the Handoff of any `in_progress` task.
- **End, or when context is getting long:** update the task's Handoff and `tasks/BOARD.md`, and add a `tasks/LOG.md` entry.
- Formats: tasks in [tasks/README.md](tasks/README.md), ADRs in [docs/adr/README.md](docs/adr/README.md).

## Working rules

- Follow the phases. Never skip a gate; stop and wait for my explicit approval.
- No product code before Phase 3 is approved. Throwaway spikes go in `spikes/`, and only with my approval.
- When a decision matters, ask me with options and your recommendation instead of guessing.
- The docs are the source of truth. If the implementation needs a spec change, propose it before making it.
- Record significant decisions as ADRs.
- Keep the task file, `BOARD.md` and `LOG.md` current. Write a handoff before ending a session or when your context is getting long.
- Make small, focused commits with clear messages, and commit at least at every checkpoint.
- Never push or create remote repos without asking me first.
- Don't add a dependency without explaining why.
