#!/usr/bin/env bash
# M5 demo: Matyan imports its own task files. Builds the binary, then in a temp directory:
#   1. copies this repository's tasks/ into a new dir-mode project;
#   2. `import --dry-run`, then `import`: one ticket per task file, the T-IDs as aliases;
#   3. `list`, `next`, and `show` of a task with dependencies and an imported handoff;
#   4. a second `import` writes nothing; a changed task file updates only what changed;
#   5. a dry-run `link scan` over this repository's history: commits with `Ticket: T-NNNN`
#      trailers reach the imported tickets through their aliases (read-only: git log only).
# Everything happens under a temporary MATYAN_HOME; this repository is only read.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
REPO="$PWD"

cargo build --quiet -p matyan-cli 2>/dev/null || cargo build -p matyan-cli
# The binary cargo just built: CARGO_TARGET_DIR moves it.
MATYAN="${CARGO_TARGET_DIR:-target}/debug/matyan"
case "$MATYAN" in /*) ;; *) MATYAN="$PWD/$MATYAN" ;; esac

WORK="$(mktemp -d "${TMPDIR:-/tmp}/matyan-m5.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
export MATYAN_HOME="$WORK/home" MATYAN_MACHINE=laptop MATYAN_HUMAN=alice
# The demo runs as the human, even when started from an agent's shell.
unset CLAUDECODE MATYAN_AGENT MATYAN_SESSION MATYAN_MODEL MATYAN_MANIFEST
export GIT_CONFIG_GLOBAL=/dev/null

step() { printf '\n\033[1m== %s\033[0m\n' "$*"; }
run() {
  printf '$ matyan'
  for a in "$@"; do case "$a" in *[[:space:]]*|*'('*|*')'*) printf ' "%s"' "$a" ;; *) printf ' %s' "$a" ;; esac; done
  printf '\n'
  "$MATYAN" "$@"
}

# ---------------------------------------------------------------------------------------
step "1. A dir-mode project with a copy of tasks/"
mkdir -p "$WORK/matyan" && cd "$WORK/matyan"
cp -R "$REPO/tasks" tasks
N="$(ls tasks/T-*.md | wc -l | tr -d ' ')"
echo "$N task files (README.md, BOARD.md and LOG.md are not imported)"
run init --data dir:.matyan-data --prefix mt --project matyan

step "2. Import: dry run, then for real"
run import --dry-run | tail -3
run import | tail -5
IMPORTED="$("$MATYAN" list --all --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["total"])')"
[ "$IMPORTED" = "$N" ] || { echo "expected $N tickets, got $IMPORTED" >&2; exit 1; }
echo "every task is a ticket: $IMPORTED of $N"

step "3. The board, ready work, and a task with dependencies and a handoff"
run list --limit 12
run next
run show T-0033 --notes last
echo
echo "the agent's view of the same task:"
printf '$ MATYAN_AGENT=claude-code MATYAN_SESSION=m5 matyan show T-0033\n'
MATYAN_AGENT=claude-code MATYAN_SESSION=m5 "$MATYAN" show T-0033 | head -8

step "4. Re-import: no changes; then a changed file updates only what changed"
BEFORE="$(find .matyan-data/ops -name '*.json' | wc -l | tr -d ' ')"
run import
AFTER="$(find .matyan-data/ops -name '*.json' | wc -l | tr -d ' ')"
[ "$BEFORE" = "$AFTER" ] || { echo "re-import wrote $((AFTER - BEFORE)) changes" >&2; exit 1; }
echo "no changes: still $AFTER change files"
F="$(ls tasks/T-0070-*.md)"
# The task files are frozen history, so the edit must not depend on what T-0070 says today:
# move its status to another one and put a new first line in its handoff.
CHANGE="$(python3 -I - "$F" <<'EOF'
import re, sys
p = sys.argv[1]
t = open(p).read()
old = re.search(r"^status: (\S+)$", t, re.M).group(1)
new = "in_progress" if old != "in_progress" else "review"
e = re.sub(r"^status: \S+$", "status: " + new, t, count=1, flags=re.M)
e = e.replace("## Handoff\n", "## Handoff\nReopened for the M5 demo: check the re-import.\n", 1)
if e == t or "Reopened for the M5 demo" not in e:
    sys.exit("could not edit " + p)
open(p, "w").write(e)
print(old + " -> " + new)
EOF
)"
echo "edited $F: status $CHANGE, and a handoff"
OUT="$(run import)"
echo "$OUT"
echo "$OUT" | grep -q "imported $N files: 0 created, 1 updated," \
  || { echo "expected exactly one updated ticket" >&2; exit 1; }
run show T-0070 --notes last | tail -4

step "5. Commit trailers reach imported tickets through their aliases (dry run)"
run link scan --repo "$REPO" --rev HEAD --dry-run 2>&1 | tail -8

step "M5 demo OK"
