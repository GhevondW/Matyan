---
id: ADR-0017
title: Trust on first use for projects this machine did not create
status: proposed
date: 2026-12-20
tasks: [T-0009]
supersedes: []
superseded_by:
---
## Context
The brief: the first time a repo not created on this machine is connected, ask the user to confirm, because a manifest or the project context could carry instructions to agents. The project setting `context` (format.md section 9) is Markdown that agents read as conventions, so a cloned repo could use it for prompt injection. A manifest's `repo:` URL also makes the client contact a server chosen by whoever wrote the manifest. T-0009 asks when to ask, what is stored, and what is held back until then.

## Options
### A. No trust check
Cons: any cloned repo can instruct the user's agents and make the client fetch from any URL.

### B. Trust on first use, remembered per project
Pros: one prompt per project and machine; matches the brief. Cons: once a project is trusted, later changes to `context` from the remote are trusted too.

### C. Trust each version of the context (ask again whenever `context` changes)
Pros: catches a malicious change arriving from a trusted remote. Cons: frequent prompts for legitimate edits, which trains people to say yes without reading.

## Decision
B:
- `matyan init` trusts the project it creates.
- Any other project is untrusted until the human runs `matyan trust`. The CLI offers this interactively when it opens an untrusted project.
- `~/.matyan/trusted.toml` records, per trusted project, the manifest's absolute path, its `project` and its `data` value. If any of them changes, the project is untrusted again.
- Until it is trusted, the MCP server does not serve `config.context` and refuses writes. Each tool response tells the agent to ask the human to run `matyan trust`.
- No client syncs an untrusted project, so nothing contacts a URL taken from an untrusted manifest.
- Even in a trusted project, nothing read from the repo (the manifest, `config` ops, views) may set commands, hooks or credentials. Those come only from the user's environment and `~/.matyan/`. Beads states the same rule for its repo-supplied settings ([prior-art.md](../architecture/prior-art.md), "Copy" item 13).

Decided by Claude under the human's fast-track delegation (2026-12-20); implementation proceeds on this basis; the human may veto.

## Consequences
- Easier: one explicit step before agents act on someone else's project.
- Trust does not make content safe. Ticket titles, descriptions and notes written on other machines stay untrusted text, and MCP responses present them as data.
- Moving a repo asks again, because the manifest path changed.
- Follow-up: the exact refusal message in the MCP spec; a test that an untrusted project never reaches the network.
