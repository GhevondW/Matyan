#!/bin/sh
# Runs one headless Claude Code agent on a fresh fixture repo and checks how it used Matyan.
#   sh tools/skill-test/run.sh <work dir> [with-skill|baseline] [model]
# with-skill (default) copies this checkout's skill and the SessionStart hook into the fixture.
# baseline adds neither, and refuses to run while a personal matyan skill is installed.
# Exits 0 only when every check passes. Needs claude, git, python3 and matyan (or $MATYAN).
set -eu
[ $# -ge 1 ] && [ $# -le 3 ] || { echo "usage: sh run.sh <work dir> [with-skill|baseline] [model]" >&2; exit 2; }
MODE=${2:-with-skill}; MODEL=${3:-sonnet}
case $MODE in with-skill|baseline) ;; *) echo "run.sh: mode must be with-skill or baseline" >&2; exit 2 ;; esac
HERE=$(cd "$(dirname "$0")" && pwd -P)
SKILL=$(cd "$HERE/../../.claude/skills/matyan" && pwd -P)
MATYAN=${MATYAN:-matyan}; export MATYAN
for c in claude git python3 "$MATYAN"; do
  command -v "$c" >/dev/null || { echo "run.sh: $c not found" >&2; exit 2; }
done

# A personal skill named matyan would be loaded instead of (or besides) the one under test.
PERSONAL=$HOME/.claude/skills/matyan
if [ -e "$PERSONAL" ]; then
  if [ "$MODE" = baseline ]; then
    echo "run.sh: $PERSONAL is installed, so the baseline agent would load it; move it away first" >&2; exit 2
  fi
  if [ "$(cd "$PERSONAL" && pwd -P)" != "$SKILL" ]; then
    echo "run.sh: $PERSONAL is not this checkout's skill ($SKILL) and would shadow it; repoint or move it" >&2; exit 2
  fi
fi

# The fixture and the agent must share one machine state: the fixture's default.
unset MATYAN_HOME
sh "$HERE/make-fixture.sh" "$1"
W=$(cd "$1" && pwd -P)
# The fixture's machine state (trust, config): the agent's matyan commands and hook use it too.
export MATYAN_HOME="$W/matyan-home"
cd "$W/app"
if [ "$MODE" = with-skill ]; then
  mkdir -p .claude/skills
  cp -R "$SKILL" .claude/skills/matyan
  printf '{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"%s prime --hook"}]}]}}\n' "$MATYAN" > .claude/settings.json
  git add .claude && git commit -qm "Claude Code skill and hook" && git push -q origin main
fi
BEFORE=$(git rev-parse HEAD)

# The agent must not inherit this shell's Matyan identity.
RC=0
env -u CLAUDECODE -u MATYAN_AGENT -u MATYAN_SESSION -u MATYAN_MODEL \
  claude -p "$(cat "$HERE/prompt.txt")" --model "$MODEL" --output-format stream-json --verbose \
  --strict-mcp-config --allowedTools "Bash Read Edit Write Glob Grep Skill" --permission-mode acceptEdits \
  --max-budget-usd 3 > "$W/run.jsonl" 2> "$W/run.err" || RC=$?
grep -q '"type":"result"' "$W/run.jsonl" || {
  echo "run.sh: the agent run did not finish (claude exit $RC); see $W/run.err" >&2; exit 1
}

unset CLAUDECODE MATYAN_AGENT MATYAN_SESSION MATYAN_MODEL
exec python3 "$HERE/check.py" "$W" "$BEFORE"
