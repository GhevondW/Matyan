# Matyan

Matyan (Armenian for "record book", as in Matenadaran) is an open-source, agent-first ticket tracker that stores its data in git.

It is built for one person running many AI agents across several projects and machines. Agents use it through MCP; the human uses a CLI, and later a TUI or a small local web board. Git is the only storage and transport: there is no database server and no hosted backend.

## Status

Design stage: no code yet. The goals, the phase plan and the decisions already made are in [docs/BRIEF.md](docs/BRIEF.md).

## Layout

| Path | Contents |
|---|---|
| `docs/BRIEF.md` | Project brief, the source of truth |
| `docs/architecture/` | Architecture, prior-art notes, recorded clarifications (Phase 1) |
| `docs/adr/` | Architecture decision records |
| `docs/spec/` | Format, daemon, MCP and CLI specs (Phase 2) |
| `tasks/` | Task files, `BOARD.md` and `LOG.md`, until Matyan tracks itself |

## License

MIT, see [LICENSE](LICENSE). Open question 12 of the brief (MIT or Apache-2.0) reviews this in Phase 1.
