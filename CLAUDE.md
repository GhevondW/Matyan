# Matyan

Agent-first ticket tracker that stores its data in git. **Source of truth: [docs/BRIEF.md](docs/BRIEF.md).** Read it at the start of a session unless it is already in your context.

## Current phase

**Phase 4, after M6** (2026-12-20). M0–M6 are implemented, each with a checkpoint demo in `demo/`, and Matyan tracks itself (T-0070). The human accepted every ADR, the specs, the plan and the milestones on 2026-12-20 ([clarifications.md](docs/architecture/clarifications.md)). Current work and open items are in Matyan (`matyan list`) and in `docs/architecture/ARCHITECTURE.md` ("Still open").

Phases: 0 Bootstrap → 1 Architecture → 2 Spec → 3 Plan → 4 Implement (milestones M1–M6).

## Standing permissions (granted by the human, 2026-12-20)

- Commit and push without asking. Still ask before anything destructive: force-push, rewriting history, deleting branches.
- Design calls in the fast track, including the human UI, are delegated to Claude. Record each one as an ADR.
- Where these permissions conflict with the working rules below, the permissions win.

## Session routine

Matyan tracks its own work since 2026-12-20 (T-0070). The files in `tasks/` are frozen history: they were imported as tickets, which keep their T-IDs as aliases (`matyan show T-0070` works). Here, "the task file and `BOARD.md`" in the working rules means the Matyan ticket; `tasks/LOG.md` stays the session log.

- **How to use Matyan as an agent:** the `matyan` skill ([.claude/skills/matyan/SKILL.md](.claude/skills/matyan/SKILL.md)). The SessionStart hook in `.claude/settings.json` runs `matyan prime --hook`, which prints the snapshot and gives each session its own `MATYAN_SESSION`.
- **Start:** `matyan prime` (or the MCP `resume` tool; `.mcp.json` registers `matyan mcp`): what you hold, handoff notes, ready work, the inbox. Then `matyan next --claim` (or `matyan claim <id>`).
- **While working:** `matyan update`, `matyan comment`; commit code with a `Ticket: <id>` trailer; `matyan ask` for decisions only the human can make.
- **End, or when context is getting long:** `matyan handoff <id> "<where you stopped, what's next, files touched>"` (`--release` when you stop), then `matyan sync`. Add a `tasks/LOG.md` entry at every checkpoint.
- The CLI writes as the agent `claude-code` when `CLAUDECODE=1` is set; set `MATYAN_SESSION` to keep one identity across commands.
- Formats: tickets in [docs/spec/format.md](docs/spec/format.md), commands in [docs/spec/cli.md](docs/spec/cli.md), ADRs in [docs/adr/README.md](docs/adr/README.md).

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
