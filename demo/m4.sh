#!/usr/bin/env bash
# M4 demo: the agent workflow end to end, through the CLI as an agent with a shell uses it.
# Builds the binary, then in temp directories:
#   1. branch mode in a fresh code repo: the human sets up a project (context, a human-only
#      status, tickets with dependencies);
#   2. agent session w1: prime, next, next --claim, a work-log comment, ask_human; the human
#      answers and w1 gets the `answered` notice; w1 is refused the human-only status and
#      hands off without releasing;
#   3. a new session w2 resumes, takes the claim back from w1 (which is told), commits code
#      with a `Ticket:` trailer, links it with `link scan`, and hands off for review;
#   4. dir mode on two machines (the second simulated with a copy): concurrent edits become a
#      conflict, reviewed in the inbox and resolved with `matyan resolve`; both machines agree.
# Everything happens under a temporary MATYAN_HOME; nothing outside it is touched.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

cargo build --quiet -p matyan-cli 2>/dev/null || cargo build -p matyan-cli
# The binary cargo just built: CARGO_TARGET_DIR moves it.
MATYAN="${CARGO_TARGET_DIR:-target}/debug/matyan"
case "$MATYAN" in /*) ;; *) MATYAN="$PWD/$MATYAN" ;; esac

WORK="$(mktemp -d "${TMPDIR:-/tmp}/matyan-m4.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
export MATYAN_HOME="$WORK/home" MATYAN_MACHINE=laptop MATYAN_HUMAN=alice
# Each command chooses its actor explicitly below, even when started from an agent's shell.
unset CLAUDECODE MATYAN_AGENT MATYAN_SESSION MATYAN_MODEL MATYAN_MANIFEST CLAUDE_ENV_FILE
export GIT_CONFIG_GLOBAL=/dev/null GIT_AUTHOR_NAME=demo GIT_AUTHOR_EMAIL=demo@example.invalid
export GIT_COMMITTER_NAME=demo GIT_COMMITTER_EMAIL=demo@example.invalid

step() { printf '\n\033[1m== %s\033[0m\n' "$*"; }
show_args() {
  for a in "$@"; do case "$a" in *[[:space:]]*|*'('*|*')'*|*'['*) printf ' "%s"' "$a" ;; *) printf ' %s' "$a" ;; esac; done
  printf '\n'
}
# As the human.
run() { printf '$ matyan'; show_args "$@"; "$MATYAN" "$@"; }
# As session $1 of the agent claude-code (compact output, as an agent sees it).
agent() {
  local s="$1"; shift
  printf '[agent #%s] $ matyan' "$s"; show_args "$@"
  MATYAN_AGENT=claude-code MATYAN_SESSION="$s" "$MATYAN" "$@"
}
# A command that must fail with exit code $1.
must_fail() {
  local want="$1"; shift
  local code=0
  "$@" || code=$?
  if [ "$code" != "$want" ]; then echo "expected exit $want, got $code" >&2; exit 1; fi
  echo "(exit $code, as expected)"
}
json() { python3 -c "import json,sys; d=json.load(sys.stdin); print(eval(sys.argv[1], {'d': d}))" "$1"; }
id_of() { "$MATYAN" list --all --json | json "[t['id'] for t in d['tickets'] if t['title']=='$1'][-1]"; }

# ---------------------------------------------------------------------------------------
step "1. The human sets up a project in a code repo"
mkdir -p "$WORK/code" && cd "$WORK/code"
git init -q -b main
echo "# demo" > README.md && git add README.md && git commit -qm "Initial commit"
run init --prefix mt
run config set human_only '["done"]'
printf 'Run the tests before every commit.\nEnd commit messages with a "Ticket: <id>" trailer.\n' > "$WORK/context.md"
run config set context --file "$WORK/context.md"
run create "Parse the config file" -p 1 -l core -d "Read .matyan.toml and validate it.
- [ ] parser
- [ ] errors with line numbers"
PARSE="$(id_of "Parse the config file")"
run create "Report config errors in doctor" -p 1 --dep "$PARSE"
DOCTOR="$(id_of "Report config errors in doctor")"
run create "Document the config keys" -p 3
DOCS="$(id_of "Document the config keys")"
run list

# ---------------------------------------------------------------------------------------
step "2. Agent session w1: prime, next, claim, work log, a question"
agent w1 prime
echo
agent w1 next
agent w1 next --claim
agent w1 comment "$PARSE" "Parser skeleton done; error positions next." --kind worklog
agent w1 ask "Should unknown keys be an error or a warning?" -o "error" -o "warning" --ticket "$PARSE"
Q="$("$MATYAN" inbox --json | json "d['asks'][0]['short']")"

step "The human answers from the inbox"
run inbox
run answer "$Q" --option 2

step "w1's next call carries the answer (once); the human-only status is refused"
agent w1 show "$PARSE"
must_fail 4 agent w1 update "$PARSE" -s done
agent w1 handoff "$PARSE" "Done: parser, unknown keys warn (answer $Q).
Next: error positions.
Files: src/config.rs"
echo "(session w1 ends here, still holding $PARSE)"

# ---------------------------------------------------------------------------------------
step "3. A new session w2 resumes and continues"
agent w2 resume --model claude-opus-5-5
agent w2 claim "$PARSE" --takeover
echo "w1, if it were still running, would hear of it on its next call:"
agent w1 next

step "w2 commits code with a Ticket: trailer, and links it"
mkdir -p src && echo "// config parser" > src/config.rs && git add src/config.rs
git commit -qm "Parse .matyan.toml" -m "Ticket: $PARSE"
git log -1 --format='%h %s%n%n%b'
run link scan
run link scan
agent w2 handoff "$PARSE" "Done: parser and error positions; commit linked.
Next: review." --release -s review
run inbox
run update "$PARSE" -s done
agent w2 next

# ---------------------------------------------------------------------------------------
step "4. Two machines, one conflict, resolved from the shell (dir mode)"
mkdir -p "$WORK/laptop" && cd "$WORK/laptop"
run init --data dir:.matyan-data --prefix pl --project plain
run create "Pick a database" -p 2 -d "Options: SQLite, plain files."
DB="$(id_of "Pick a database")"
echo "copying the project to a second machine (desk, human bob):"
mkdir -p "$WORK/desk" && (cd "$WORK/laptop" && tar cf - --exclude ./.matyan .) | (cd "$WORK/desk" && tar xf -)
desk() {
  printf '[desk] $ matyan'; show_args "$@"
  (cd "$WORK/desk" && MATYAN_HOME="$WORK/desk-home" MATYAN_MACHINE=desk MATYAN_HUMAN=bob "$MATYAN" "$@")
}
desk trust --yes
agent l1 update "$DB" -p 0      # on laptop, by an agent
desk update "$DB" -p 3
sync_dirs() {  # copy new change files both ways, as `matyan sync` does for git data
  for pair in "$WORK/desk:$WORK/laptop" "$WORK/laptop:$WORK/desk"; do
    from="${pair%%:*}"; to="${pair#*:}"
    ( cd "$from/.matyan-data" && for f in ops/*/*.json; do
        [ -e "$to/.matyan-data/$f" ] || { mkdir -p "$to/.matyan-data/$(dirname "$f")"; cp "$f" "$to/.matyan-data/$f"; }
      done )
  done
}
sync_dirs
run inbox
CF="$("$MATYAN" conflicts --json | json "d['conflicts'][0]['id']")"
run show "$CF"
run resolve "$CF" --ours
sync_dirs
echo "desk after the next sync:"
desk show "$DB" --notes none
desk conflicts --all

step "M4 demo OK"
