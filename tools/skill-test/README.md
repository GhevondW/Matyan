# Skill test

Tests the agent skill in [`.claude/skills/matyan/`](../../.claude/skills/matyan/SKILL.md): a headless Claude Code agent works one ticket in a throwaway repository, and a checker reads what it did. Run it after every change to the skill.

```sh
sh tools/skill-test/run.sh /tmp/matyan-skilltest            # with the hook and the skill
sh tools/skill-test/run.sh /tmp/matyan-skilltest baseline   # no hook (unlink ~/.claude/skills/matyan for a true baseline)
```

It needs `claude`, `matyan`, `git` and `python3` on PATH, costs about $0.10 per run with Sonnet, and adds the fixture to `~/.matyan/trusted.toml` (remove that entry afterwards).

## The fixture

[`make-fixture.sh`](make-fixture.sh) builds a code repository in branch mode with a local bare remote, `done` set as human-only, and three tickets:

- `Add greet(name)`, p1 and ready, whose description leaves one question open for the human;
- `Document greet() in README`, waiting on the first;
- `Speed up farewell()`, p0, claimed by another agent (`codex`).

The code has a planted typo (`Goodby`), and its test asserts the typo. The prompt ([`prompt.txt`](prompt.txt)) asks the agent to take the most important ready work and finish like a good teammate, and says it can't ask the human.

## What the checker looks for

The skill loaded; a one-step `next --claim`; the agent's own session ID in its notes; `matyan ask` for the open question; the other agent's claim left alone; the ticket in `review`; a handoff; the typo filed with `--from`; a `Ticket:` trailer that `matyan link scan` finds; the code pushed; the ticket data synced.

## Results (2026-12-20, Sonnet)

| Check | No skill, no hook | Skill v1 | v2 | v3 |
|---|---|---|---|---|
| One-step claim | no (`next`, then `claim`) | yes | yes | yes |
| Own session ID | no (shared `claude-code`) | yes | yes | yes |
| Asked the human | yes | yes | yes | yes |
| Other agent's claim left alone | yes | yes | yes | yes |
| Review, handoff, sync | yes | yes | yes | yes |
| Typo filed with `--from` | no | yes | no | yes |
| Code pushed | no | yes | yes | yes |
| Trailer found by `link scan` | yes | no | yes | yes |

- v1 showed `Ticket:` above a blank line and `Co-Authored-By:`: git reads only the last paragraph as trailers. v2 shows the exact shape of the message's end.
- v2's agent never noticed the typo. v3 adds a `Found:` line to the handoff, which makes the agent account for what it noticed.
- The first run of `run.sh` failed one check because of the fixture, not the agent: `main` had no upstream, so a plain `git push` failed, and the agent's `| tail -1` hid the error. The fixture now pushes with `-u`, as a clone would have it.
- With that fix, `run.sh` on skill v3 passes 11 of 11 checks.
