#!/usr/bin/env bash
# M1 demo: Matyan on one machine. Builds the binary, then in temp directories:
#   1. branch mode in a fresh code repo: init, tickets with a dependency, edits, comments,
#      claim/release/next, search, ask/answer, a hand-edited view, and proof that the code
#      repo's `git status` and the data branch are untouched;
#   2. dir mode: the same basics, a simulated second machine whose change creates a conflict
#      that is reviewed and resolved, an invalid file that blocks the project, and doctor.
# Everything happens under a temporary MATYAN_HOME; nothing outside it is touched.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

cargo build --quiet -p matyan-cli 2>/dev/null || cargo build -p matyan-cli
# The binary cargo just built: CARGO_TARGET_DIR moves it.
MATYAN="${CARGO_TARGET_DIR:-target}/debug/matyan"
case "$MATYAN" in /*) ;; *) MATYAN="$PWD/$MATYAN" ;; esac

WORK="$(mktemp -d "${TMPDIR:-/tmp}/matyan-m1.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
export MATYAN_HOME="$WORK/home" MATYAN_MACHINE=laptop MATYAN_HUMAN=alice
# The demo runs as the human, even when started from an agent's shell.
unset CLAUDECODE MATYAN_AGENT MATYAN_SESSION MATYAN_MODEL MATYAN_MANIFEST
export GIT_CONFIG_GLOBAL=/dev/null GIT_AUTHOR_NAME=demo GIT_AUTHOR_EMAIL=demo@example.invalid
export GIT_COMMITTER_NAME=demo GIT_COMMITTER_EMAIL=demo@example.invalid

step() { printf '\n\033[1m== %s\033[0m\n' "$*"; }
run() {
  printf '$ matyan'
  for a in "$@"; do case "$a" in *[[:space:]]*|*'('*|*')'*) printf ' "%s"' "$a" ;; *) printf ' %s' "$a" ;; esac; done
  printf '\n'
  "$MATYAN" "$@"
}
# A command that must fail with exit code $1.
must_fail() {
  local want="$1"; shift
  local code=0
  "$@" || code=$?
  [ "$code" = "$want" ] || { echo "expected exit $want, got $code" >&2; exit 1; }
  echo "(exit $code, as expected)"
}
# The ID of the newest ticket with this title.
id_of() { "$MATYAN" list --all --json | python3 -c "import json,sys; t=[x['id'] for x in json.load(sys.stdin)['tickets'] if x['title']==sys.argv[1]]; print(t[-1])" "$1"; }

# ---------------------------------------------------------------------------------------
step "1. Branch mode in a fresh code repo"
mkdir -p "$WORK/code" && cd "$WORK/code"
git init -q -b main
echo "# demo" > README.md && git add README.md && git commit -qm "Initial commit"
STATUS_BEFORE="$(git status --porcelain)"
run init --prefix mt

step "Three tickets, one waiting for another"
run create "Design the index schema" -p 1 -l core -d "Tables, keys and the refresh fast path."
SCHEMA="$(id_of "Design the index schema")"
run create "Write the ingest" -p 1 -l core --dep "$SCHEMA"
INGEST="$(id_of "Write the ingest")"
run create "Benchmark refresh" -p 3 --from "$SCHEMA"
BENCH="$(id_of "Benchmark refresh")"
run list

step "Edit, comment, claim and hand off"
run update "$SCHEMA" --add-label m1 --append "Indexed on (deleted, category, priority)."
run comment "$SCHEMA" "Started on the DDL." --kind worklog
run claim "$SCHEMA"
run next
run handoff "$SCHEMA" "Done: DDL. Next: indexes. Files: crates/matyan-index/src/schema.rs" --release
run update "$SCHEMA" -s done
run next
run show "$INGEST"

step "Search, ask and answer"
run search refresh
run ask "Benchmark on SSD only, or also on a network disk?" -o "SSD only" -o "both" --ticket "$BENCH"
Q="$("$MATYAN" inbox --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["asks"][0]["short"])')"
run inbox
run answer "$Q" --option 1

step "A view, edited by hand, becomes a change"
VIEWS="$("$MATYAN" views path)"
echo "views in $VIEWS"
cat "$VIEWS/$BENCH.md"
python3 - "$VIEWS/$BENCH.md" <<'EOF'
import sys
p = sys.argv[1]
t = open(p).read()
t = t.replace("title: Benchmark refresh", "title: Benchmark refresh and rebuild")
t = t.replace("priority: 3", "priority: 2")
open(p, "w").write(t)
EOF
sleep 1.2   # an edit younger than 1 second waits, in case the editor is still saving
run show "$BENCH" --notes none
echo "the change it wrote (actor via view):"
DATA="$(git rev-parse --path-format=absolute --git-common-dir)/matyan/data"
NEWEST="$(ls -1 "$DATA"/ops/*/*.json | sort | tail -1)"
python3 -c 'import json,sys; c=json.load(open(sys.argv[1])); print(json.dumps({"actor": c["actor"], "ops": c["ops"]}, indent=1))' "$NEWEST"

step "The code repo is untouched; the data waits in the git dir for sync (M3)"
echo "git status before init: '$STATUS_BEFORE'"
echo "git status now:"; git status --porcelain
echo "pending change files in $DATA:"; ls -1 "$DATA"/ops/*/ | head -20
echo "git log matyan-data:"; git log --oneline matyan-data
run doctor

# ---------------------------------------------------------------------------------------
step "2. Dir mode: a plain directory, no git"
mkdir -p "$WORK/plain" && cd "$WORK/plain"
run init --data dir:.matyan-data --prefix pl --project plain
run create "Pick a database" -p 1 -d "Options: SQLite, plain files."
DB="$(id_of "Pick a database")"
run create "Write the docs" --dep "$DB"
run list --long

step "A second machine (simulated with a copy), and a conflict"
cp -R "$WORK/plain" "$WORK/plain-desk"
( cd "$WORK/plain-desk" && MATYAN_MACHINE=desk MATYAN_HUMAN=bob "$MATYAN" trust --yes >/dev/null \
  && MATYAN_MACHINE=desk MATYAN_HUMAN=bob "$MATYAN" update "$DB" -p 0 >/dev/null )
run update "$DB" -p 2
echo "copying the desk's new change file over, as sync will (M3):"
( cd "$WORK/plain-desk/.matyan-data" && for f in ops/*/*.json; do
    [ -e "$WORK/plain/.matyan-data/$f" ] || { mkdir -p "$WORK/plain/.matyan-data/$(dirname "$f")"; cp "$f" "$WORK/plain/.matyan-data/$f"; echo "  $f"; }
  done )
run inbox
CF="$("$MATYAN" conflicts --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["conflicts"][0]["id"])')"
run show "$CF"
run resolve "$CF" --theirs
run show "$DB" --notes none

step "An invalid file blocks the project until doctor fixes it"
MONTH="$(ls "$WORK/plain/.matyan-data/ops" | head -1)"
echo '{"hand":"made"}' > "$WORK/plain/.matyan-data/ops/$MONTH/20261220T000000000Z-0-00000000000000000000000000000000.json"
printf '$ matyan list\n'; must_fail 6 "$MATYAN" list       # E_INVALID_DATA: nothing is served
printf '$ matyan doctor\n'; must_fail 6 "$MATYAN" doctor   # its FAIL line names the file
run doctor --quarantine
run list

step "Prime and resume, as an agent would see them"
MATYAN_AGENT=claude-code MATYAN_SESSION=demo1 "$MATYAN" claim "$DB" >/dev/null
printf '$ MATYAN_AGENT=claude-code MATYAN_SESSION=demo1 matyan prime\n'
MATYAN_AGENT=claude-code MATYAN_SESSION=demo1 "$MATYAN" prime
printf '\n$ MATYAN_AGENT=claude-code MATYAN_SESSION=demo1 matyan resume\n'
MATYAN_AGENT=claude-code MATYAN_SESSION=demo1 "$MATYAN" resume

step "M1 demo OK"
