---
id: ADR-0021
title: Twelve agent tools over MCP and the CLI, with compare-and-set guards
status: accepted
date: 2026-12-20
tasks: [T-0012]
supersedes: []
superseded_by:
---
## Context
The brief lists the agent-facing MCP tools and asks to keep them to about 10, with compact output by default and full detail on request: `next`, `get`, `search`, `claim`, `release`, `create` (with `discovered_from`), `update`, `comment`, `handoff`, `resume`, `ask_human`, `sync`. Requirement R1 lets agents resolve conflicts ([ADR-0008](0008-semantic-conflicts-and-inbox.md)). An agent that lost a claim must learn of it on its next tool call. Every op records provenance.

Prior art adds two findings ([prior-art.md](../architecture/prior-art.md)). F1: agents are moving from MCP to the CLI. Backlog.md 2.0 removed its MCP server, and Beads tells agents to prefer "CLI + hooks", putting MCP's context cost at 10–50k tokens against 1–2k. F2: the most common real bug with several agents on one machine is a write based on a stale read, which `seen` cannot catch on one replica ([ADR-0006](0006-causality-with-seen-vectors.md)).

## Options
### A. MCP only, the brief's twelve tools
Pros: matches the brief. Cons: clients that can run a shell pay the schema cost for nothing; no hook for session start.

### B. CLI only (Backlog.md 2.0)
Pros: smallest context cost. Cons: MCP-only clients can't use Matyan.

### C. Both: the twelve tools over MCP, each with a CLI twin, plus `matyan prime`
Pros: every client is served; the CLI and MCP share one engine call per tool. Cons: two surfaces to keep in step.

### D. More MCP tools (`resolve`, `conflicts`, `inbox`, `link`, `delete`)
Cons: every tool's schema costs tokens in every session and gives agents more ways to pick wrongly; well over "about 10".

## Decision
C. The exact schemas, outputs and errors are in [mcp.md](../spec/mcp.md):
- `next`, `get`, `search`: ready work, one ticket, full-text search. `detail: "full"` adds everything.
- `claim`, `release`: leases per format.md section 8.6. A claim on a ticket someone else holds is refused before anything is written; an agent may take over only from another session of itself.
- `create` (with `discovered_from`), `update` (fields, sets, description, delete, and `resolve` with a conflict ID and a choice), `comment`, `handoff`.
- `resume`: the agent's held and recent tickets with handoff notes, its questions, open conflicts and the project conventions. It is the call to make at session start and after compaction.
- `ask_human`, `sync`.

**The CLI is a first-class agent interface.** Every tool has a CLI twin with the same rules, guards and errors, and a `--json` output ([cli.md](../spec/cli.md) section 7). The twin has the tool's name (`get` is an alias of `show`), except `ask` for `ask_human`. `matyan prime` prints a bounded session-start snapshot (at most 600 tokens) for SessionStart and compaction hooks, as `resume` does over MCP; `prime --hook` also gives the agent's later shell commands one session identity ([cli.md](../spec/cli.md) section 6.27).

**Compare-and-set guards (F2).** Writes accept `if_rev` (the ticket revision the agent read) and `if_status`. The engine checks them under the write lock; a mismatch writes nothing and returns the current value. Across replicas, conflicts still come from `seen`.

Actor, notices and `human_only` checks follow mcp.md sections 2–4: the name comes from `MATYAN_AGENT`, else from `clientInfo.name`, and is cleaned to fit format.md section 4.2; every response starts with pending notices, such as a lost claim or an untrusted project ([ADR-0017](0017-trust.md)).

Decided by Claude under the human's fast-track delegation (2026-12-20), and accepted by the human on 2026-12-20 ("approve nex steps continue"; [clarifications.md](../architecture/clarifications.md)).

## Consequences
- Easier: agents pick the cheaper surface; a stale overwrite on one machine is refused instead of silently winning.
- Harder: two surfaces share one engine call per tool and must not drift; tests run each tool through both.
- The guards are specified in mcp.md section 3.9 and in the CLI spec. A ticket's revision is the HLC of the last change that touched it; a guard fails with `E_STALE` and the current values.
- The CLI writes as kind `agent` when `MATYAN_AGENT` is set or `CLAUDECODE=1` is in the environment, and as `human` otherwise; it has no flag to claim to be human (cli.md section 2).
- Follow-up: measure in CI the token size of typical responses and of the tool schemas themselves (brief, section 6).
