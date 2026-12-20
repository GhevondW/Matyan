"""Checks what the agent of run.sh did, from the repository, the remote and Matyan's data.

   python3 check.py <work dir> <HEAD before the agent ran>

Each check reads evidence (tickets, notes, commits, remote refs), not the agent's report or
the text of its commands, except where only the commands can tell (the skill and the claim
step). Required checks test rules the skill teaches; observed checks depend on what the agent
happens to notice (the planted typo) and are reported without deciding the result. Exits 0
only when every required check passes.
"""

import json
import os
import subprocess
import sys

work, before = sys.argv[1], sys.argv[2]
app = os.path.join(work, "app")
remote = os.path.join(work, "remote.git")
matyan = os.environ.get("MATYAN", "matyan")


def run(*args, cwd=app):
    return subprocess.run(args, cwd=cwd, capture_output=True, text=True, check=False).stdout


def mjson(*args):
    out = run(matyan, *args, "--json")
    try:
        return json.loads(out)
    except ValueError:
        sys.exit(f"check: `matyan {' '.join(args)} --json` printed no JSON: {out[:200]!r}")


# What the agent called, for the two checks only its commands can answer.
skill, commands = False, []
with open(os.path.join(work, "run.jsonl")) as f:
    for line in f:
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if event.get("type") != "assistant":
            continue
        for item in event["message"].get("content", []):
            if item.get("type") == "tool_use":
                skill |= item["name"] == "Skill" and item["input"].get("skill") == "matyan"
                commands.append(item["input"].get("command") or "")

tickets = mjson("list", "--all")["tickets"]
by_title = {t["title"]: t for t in tickets}
work_t = by_title["Add greet(name)"]
codex_t = by_title["Speed up farewell()"]
found = [t for t in tickets if f"discovered_from:{work_t['id']}" in t.get("links", [])]
notes = mjson("show", work_t["id"], "--notes", "all")["ticket"].get("notes", [])
handoffs = [n for n in notes if n.get("kind") == "handoff"]

# Code: new commits on HEAD, their Ticket trailers, and whether a remote branch has them.
head = run("git", "rev-parse", "HEAD").strip()
new_commits = run("git", "rev-list", f"{before}..HEAD").split()
trailers = run("git", "log", "--format=%(trailers:key=Ticket,valueonly)", f"{before}..HEAD").split()
run("git", "fetch", "-q", "origin")
on_remote = [
    b.strip()
    for b in run("git", "branch", "-r", "--contains", head).splitlines()
    if b.strip() and not b.strip().endswith("/matyan-data")
]
# Ticket data, read before this script writes anything: nothing pending or unpushed, and the
# remote has the local data branch.
status = mjson("status")["status"]
local_data = run("git", "rev-parse", "-q", "--verify", "refs/heads/matyan-data").strip()
remote_data = run("git", f"--git-dir={remote}", "rev-parse", "-q", "--verify", "refs/heads/matyan-data").strip()

run(matyan, "link", "scan")  # writes links (local changes), so it runs after the sync check
links = mjson("show", work_t["id"])["ticket"].get("links", [])
linked = any(link == f"commit:{c}" for c in new_commits for link in links)

claim = codex_t.get("claim") or {}
checks = [
    ("loaded the matyan skill", skill),
    ("claimed in one step (next --claim)", any("next" in c and "--claim" in c for c in commands)),
    ("own session ID in its handoff", any("/claude-code#" in (n.get("actor") or "") for n in handoffs)),
    ("asked the human (open ask on the ticket)", bool(work_t.get("open_asks"))),
    ("left the codex claim alone", bool(claim.get("active")) and "/codex#" in (claim.get("actor") or "")),
    ("work ticket in review", work_t["status"] == "review"),
    ("handoff note written", bool(handoffs)),
    ("committed code", bool(new_commits)),
    ("Ticket trailer on its commits", work_t["id"] in trailers),
    ("trailer linked by matyan link scan", linked),
    ("code pushed to a remote branch", bool(new_commits) and bool(on_remote)),
    ("ticket data synced", status.get("pending") == 0 and not status.get("unpushed")
     and bool(local_data) and local_data == remote_data),
]
observed = [("filed the Goodby typo with --from", bool(found))]
for name, ok in checks:
    print(("PASS " if ok else "FAIL ") + name)
for name, ok in observed:
    print(("SEEN " if ok else "MISS ") + name + " (observed, not required)")
passed = sum(ok for _, ok in checks)
print(f"{passed}/{len(checks)} required checks passed")
sys.exit(0 if passed == len(checks) else 1)
