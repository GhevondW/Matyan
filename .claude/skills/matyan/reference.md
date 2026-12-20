# Matyan reference for agents

The full contracts are in the Matyan repository: `docs/spec/mcp.md` (tools), `docs/spec/cli.md` (commands), `docs/spec/format.md` (data). `matyan <command> --help` lists every flag.

## MCP tools and CLI commands

Both write the same changes and print the same compact text. The CLI adds `--json` and exit codes.

| MCP tool | CLI | Notes |
|---|---|---|
| `resume` | `matyan resume`; `matyan prime` (shorter, for session start) | Your held tickets with handoff notes, asks, conflicts, ready work, project context. |
| `next {claim:true}` | `matyan next --claim` | Claims the top ready ticket and shows it in full. `next` alone lists up to 3. |
| `get {id}` | `matyan show <id>` (`--full`, `--notes all`) | Works for ticket IDs, aliases (`T-0070`), conflict IDs (`cf-…`) and ask IDs (`q-…`). |
| `search {query, …}` | `matyan search "<words>"`; without words, `matyan list --compact` with `--ready`, `--held me`, `--conflicts`, `--asks`, `--all` | Both take the same filters; `search` needs words. |
| `claim {id}` | `matyan claim <id>` | Renews your own claim. `--lease 2h` for long work; `--no-start` keeps the status. |
| `release {id}` | `matyan release <id>` (`-s <status>`) | Active work goes back to the default status. |
| `create {title, discovered_from, …}` | `matyan create "<title>" --from <id> -t bug -p 2 -d "<text>"` | `--dep <id>`, `--blocks <id>`, `-l <label>`, `--claim`. |
| `update {id, …}` | `matyan update <id> -s review --if-rev <rev>` | `--append "<text>"`, `--replace "<old>" "<new>"`, `--desc -` (stdin), `--add-dep`, `--add-label`, `--resolve <cf> --choice keep`. |
| `comment {id, body, kind}` | `matyan comment <id> "<text>"` (`--kind worklog`) | `-` reads the body from stdin. |
| `handoff {id, body, release}` | `matyan handoff <id> "<text>" --release` | Shape: `Done:`, `Next:`, `Files:`, `Open:`, `Found:` (tickets filed for work found on the way) lines. |
| `ask_human {question, options, ticket, block}` | `matyan ask "<question>" -o "<a>" -o "<b>" --ticket <id> --block` | The answer arrives as an `! answered` notice. |
| `sync` | `matyan sync` | Commits, fetches, merges and pushes ticket data. Never your code branch. |

Also for agents: `matyan resolve <cf> --keep|--ours|--theirs|--pick <label>|--dismiss` and `matyan conflicts`. Human-only in practice: `init`, `trust`, `answer`, `doctor --fix`, `claim --takeover` or `release --force` of someone else's claim, `ui`.

## Reading the output

- **T-line:** `<id> <status> p<priority> [<flags>] <title>`. Flags: `held:<actor>` (`held:me` is you; `held:#<session>` is another session of your own agent), `wait:<ids>` (dependencies not done), `cf:<n>` (unresolved conflicts), `ask:<n>` (open asks).
- **G-block** (one ticket): a T-line, then a META-line `type=… labels=… deps=<id>:<status> … lease=<left> rev=<hlc> by=<actor>`, then the description and the latest notes (`--- <kind> by <actor> <time>`). The `rev=` value is what `--if-rev` takes.
- **C-line** (one conflict): `<cf> <kind> <id>[ <field>]: <label> <value> by <actor> <time> | … => <result>`. `ours` is the candidate this machine wrote, `theirs` the other one.
- **Notices:** `! <kind>[ <subject>]: <text>`, first in a response. Kinds: `untrusted`, `sync_refused`, `claim_lost`, `lease_expired`, `conflict`, `changed`, `answered`, `view_rejected`, `sync_failed`, `sync_stale`.

## Errors

| Code | CLI exit | What to do |
|---|---|---|
| `E_ARG` | 2 | Fix the arguments; the message names the bad one. |
| `E_NOT_FOUND`, `E_AMBIGUOUS` | 3 | `matyan search`; use a longer ID. |
| `E_CLAIMED` | 4 | Someone else holds it: take other work (`matyan next`). If the holder is `#<session>` and you can tell it is your own earlier session, `matyan claim <id> --takeover`. |
| `E_NOT_HOLDER` | 4 | You don't hold it under this identity. Check that `MATYAN_SESSION` is the same as when you claimed, and that you didn't claim through the other interface (MCP or CLI). |
| `E_HUMAN_ONLY` | 4 | Move the ticket to `review`, or `matyan ask`. |
| `E_UNKNOWN_STATUS` | 4 | The message lists the valid statuses (`matyan config get statuses`). |
| `E_STALE` | 4 | The ticket changed since you read it; the error shows it now. Decide again; retry with the new `rev` if still right. |
| `E_CYCLE` | 4 | That dependency would close a cycle. |
| `E_NO_MATCH` | 4 | The `--replace` text occurs 0 or several times: `show` the ticket again. |
| `E_CHOICE`, `E_NOT_RESOLVABLE` | 4 | The message lists the choices that apply; a `cycle` conflict is fixed by removing a dependency. |
| `E_UNTRUSTED` | 5 | Ask the human to run `matyan trust`. |
| `E_INVALID_DATA`, `E_REMOTE_INVALID` | 6, 8 | Stop and tell the human (`matyan doctor`); never edit the data to fix it. |
| `E_SYNC` | 7 | Network or auth: local changes are safe; retry later or tell the human. |
| `E_NO_PROJECT` | 9 | No `.matyan.toml` here or above; the human runs `matyan init`. |
| `E_LOCKED` | 10 | Another process is writing: retry. |

## Environment

| Variable | Effect |
|---|---|
| `CLAUDECODE=1` (set by Claude Code) or `MATYAN_AGENT=<name>` | The CLI writes as an agent (`claude-code`, or the name). Agents can't set human-only statuses. |
| `MATYAN_SESSION=<word>` | The session part of your actor ID. Keep it the same for a whole session. |
| `MATYAN_MODEL=<model>` | Recorded in your changes' provenance. |
| `MATYAN_NONINTERACTIVE=1` | Git never prompts; sync fails fast with `E_SYNC` (auth) instead. |

## Setting up a repository for agents

- `.mcp.json`: `{"mcpServers":{"matyan":{"command":"matyan","args":["mcp"]}}}`
- `.claude/settings.json`: `{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"matyan prime --hook"}]}]}}`. It prints the snapshot at the start of each session and after compaction, and gives the session its own `MATYAN_SESSION`.
- This skill: copy or link `.claude/skills/matyan/` into the repository, or into `~/.claude/skills/` for every repository.
