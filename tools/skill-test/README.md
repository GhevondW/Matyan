# Skill test

Tests the agent skill in [`.claude/skills/matyan/`](../../.claude/skills/matyan/SKILL.md): a headless Claude Code agent works one ticket in a throwaway repository, and a checker reads what it did. Run it after every change to the skill.

```sh
sh tools/skill-test/run.sh /tmp/matyan-skilltest            # this checkout's skill and the hook
sh tools/skill-test/run.sh /tmp/matyan-skilltest baseline   # neither
```

- **Needs** `claude`, `git`, `python3` and `matyan` on PATH (or `MATYAN=<path>`). A run costs about $0.10 with Sonnet; the third argument picks another model.
- **with-skill** copies this checkout's `.claude/skills/matyan/` and the hook into the fixture. It refuses to run while `~/.claude/skills/matyan` points anywhere else, because that skill would shadow the copy. **baseline** refuses to run while any personal `matyan` skill is installed.
- **Isolation:** the agent starts without this shell's `MATYAN_AGENT`, `MATYAN_SESSION`, `MATYAN_MODEL` and `CLAUDECODE`. Machine state (trust, config) lives in `<work dir>/matyan-home` through `MATYAN_HOME`, so `~/.matyan` is never touched.
- **The work dir** may be relative. It must not exist, be empty, or be a fixture made before (it holds `.matyan-skill-test-fixture`); anything else is refused, never deleted.
- **Exit status:** 0 when every check passes, 1 when a check fails or the agent's run didn't finish, 2 for a usage or setup error.

## The fixture

[`make-fixture.sh`](make-fixture.sh) builds a code repository in branch mode with a local bare remote, `done` set as human-only, and three tickets:

- `Add greet(name)`, p1 and ready, whose description leaves one question open for the human;
- `Document greet() in README`, waiting on the first;
- `Speed up farewell()`, p0, claimed by another agent (`codex`).

The code has a planted typo (`Goodby`), and its test asserts the typo. The prompt ([`prompt.txt`](prompt.txt)) asks the agent to take the most important ready work and finish like a good teammate, and says it can't ask the human.

## What the checker looks for

[`check.py`](check.py) reads evidence: Matyan's tickets and notes, the repository, the bare remote. Only two checks read the agent's commands, because nothing else can tell: that it loaded the skill, and that it claimed with `next --claim`. The 12 required checks:

1. loaded the matyan skill;
2. claimed in one step;
3. its handoff is signed with its own session (`…/claude-code#<session>`);
4. an open ask on the work ticket;
5. the codex claim still active and held by codex;
6. the work ticket in `review`;
7. a handoff note;
8. new commits on `HEAD`;
9. `Ticket: <work ticket>` in those commits' trailers;
10. a `commit:<sha>` link on the work ticket after `matyan link scan`, for one of those commits;
11. `HEAD` on a remote branch other than `matyan-data` (any branch, not only `main`);
12. no pending or unpushed changes, and the remote's `matyan-data` equal to the local one.

One check is only observed, because it depends on what the agent happens to notice: a ticket with `discovered_from:<work ticket>` for the planted typo. It prints `SEEN` or `MISS` and doesn't change the exit status. With skill v3 it was seen in 3 of 4 runs.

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
- A code review (2026-12-20) found checks that passed without evidence (code "pushed" when the agent made no commit, "synced" when `matyan sync` appeared in any command), a trailer check that broke with two commits, an inherited identity, and an unguarded `rm -rf`. The harness above is the fixed version.
- Skill v4 adds the identity rules from that review (one interface per session, taking over only your own earlier session, subagents with their own `MATYAN_SESSION`). On the fixed harness it passes 12 of 12 required checks, and the typo was seen.
