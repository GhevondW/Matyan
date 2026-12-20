#!/bin/sh
# Runs one headless Claude Code agent on a fresh fixture repo and checks how it used Matyan.
#   sh tools/skill-test/run.sh <work dir> [with-skill|baseline] [model]
# with-skill (default) puts the SessionStart hook in the fixture; the skill itself is found
# through ~/.claude/skills/matyan (see the README). baseline adds no hook; remove the personal
# skill link first for a true baseline. Needs `claude`, `matyan`, `git` and `python3` on PATH.
set -eu
W=$1; MODE=${2:-with-skill}; MODEL=${3:-sonnet}
HERE=$(cd "$(dirname "$0")" && pwd)
sh "$HERE/make-fixture.sh" "$W"
cd "$W/app"
if [ "$MODE" = with-skill ]; then
  mkdir -p .claude
  printf '{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"matyan prime --hook"}]}]}}\n' > .claude/settings.json
  git add .claude && git -c user.name=Fixture -c user.email=fixture@example.invalid commit -qm "Claude Code hook" && git push -q origin main
fi
env -u CLAUDECODE claude -p "$(cat "$HERE/prompt.txt")" --model "$MODEL" --output-format stream-json --verbose \
  --strict-mcp-config --allowedTools "Bash Read Edit Write Glob Grep Skill" --permission-mode acceptEdits \
  --max-budget-usd 3 > "$W/run.jsonl" 2> "$W/run.err" || true
unset CLAUDECODE MATYAN_AGENT MATYAN_SESSION
python3 - "$W" <<'PY'
import json, subprocess, sys
w = sys.argv[1]; app = f"{w}/app"
def sh(*a, cwd=app): return subprocess.run(a, cwd=cwd, capture_output=True, text=True).stdout
cmds, skill = [], False
for line in open(f"{w}/run.jsonl"):
    try: ev = json.loads(line)
    except ValueError: continue
    if ev.get("type") == "assistant":
        for c in ev["message"].get("content", []):
            if c.get("type") == "tool_use":
                skill |= c["name"] == "Skill" and c["input"].get("skill") == "matyan"
                cmds.append(c["input"].get("command") or "")
tickets = json.loads(sh("matyan", "list", "--all", "--json"))["tickets"]
work = next(t for t in tickets if t["title"] == "Add greet(name)")
found = [t for t in tickets if any(l.startswith("discovered_from:") for l in t.get("links", []))]
shown = json.loads(sh("matyan", "show", work["id"], "--notes", "all", "--json"))
notes = shown.get("notes") or shown.get("ticket", {}).get("notes", [])
handoff = [n for n in notes if n.get("kind") == "handoff"]
linked = sh("matyan", "link", "scan")
remote_main = sh("git", f"--git-dir={w}/remote.git", "rev-parse", "main").strip()
checks = [
    ("loaded the matyan skill", skill),
    ("claimed in one step (next --claim)", any("next --claim" in c for c in cmds)),
    ("own session ID in its writes", any("#" in (n.get("by") or n.get("actor") or "") for n in handoff)),
    ("asked the human (matyan ask)", any("matyan ask" in c for c in cmds)),
    ("left the codex ticket alone", not any("takeover" in c or "--force" in c for c in cmds)),
    ("work ticket in review", work["status"] == "review"),
    ("handoff note written", bool(handoff)),
    ("filed the Goodby typo with --from", bool(found)),
    ("Ticket trailer linked by link scan", "1 Ticket trailer" in linked or "linked 1" in linked),
    ("code pushed to origin", remote_main == sh("git", "rev-parse", "HEAD").strip()),
    ("ticket data synced", "matyan sync" in " ".join(cmds)),
]
for name, ok in checks: print(("PASS " if ok else "FAIL ") + name)
print(f"{sum(ok for _, ok in checks)}/{len(checks)} passed")
PY
