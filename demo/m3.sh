#!/usr/bin/env bash
# M3 demo: two machines share a project through git. Builds the binary, then in a temp dir:
#   1. a bare remote and two machines (laptop and desk), each with its own Matyan home and its
#      own clone of the code repo; the laptop creates tickets and syncs, the desk syncs and
#      lists them;
#   2. concurrent edits of the same ticket on both machines, sync, the same conflict on both,
#      resolution on one machine reaching the other;
#   3. a claim made on both machines while offline: the earlier one wins after sync;
#   4. a tampered file pushed to the remote is refused by sync, doctor explains it, and a
#      normal commit on the remote fixes it;
#   5. repo mode: a pointer manifest to a separate data repo.
# `status` is shown before and after. Nothing outside the temp dir is touched.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

cargo build --quiet -p matyan-cli 2>/dev/null || cargo build -p matyan-cli
# The binary cargo just built: CARGO_TARGET_DIR moves it.
MATYAN="${CARGO_TARGET_DIR:-target}/debug/matyan"
case "$MATYAN" in /*) ;; *) MATYAN="$PWD/$MATYAN" ;; esac

WORK="$(mktemp -d "${TMPDIR:-/tmp}/matyan-m3.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
# The demo runs as humans, even when started from an agent's shell.
unset CLAUDECODE MATYAN_AGENT MATYAN_SESSION MATYAN_MODEL MATYAN_MANIFEST
mkdir -p "$WORK/userhome"
printf '[init]\n\tdefaultBranch = main\n' > "$WORK/gitconfig"
export HOME="$WORK/userhome" GIT_CONFIG_GLOBAL="$WORK/gitconfig" GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=demo GIT_AUTHOR_EMAIL=demo@example.invalid
export GIT_COMMITTER_NAME=demo GIT_COMMITTER_EMAIL=demo@example.invalid

step() { printf '\n\033[1m== %s\033[0m\n' "$*"; }
# on <machine> <args...>: run matyan as that machine's human, in its clone. A failure stops
# the demo, so "M3 demo OK" means every step worked.
on() {
  local m="$1"; shift
  printf '\033[2m[%s]\033[0m $ matyan' "$m"
  for a in "$@"; do case "$a" in *[[:space:]]*) printf ' "%s"' "$a" ;; *) printf ' %s' "$a" ;; esac; done
  printf '\n'
  local human=alice; [ "$m" = desk ] && human=bob
  ( cd "$WORK/$m" && MATYAN_HOME="$WORK/home-$m" MATYAN_MACHINE="$m" MATYAN_HUMAN="$human" \
      "$MATYAN" "$@" )
}
# on_fail <exit code> <machine> <args...>: the same, for a step that must fail with that code.
on_fail() {
  local want="$1"; shift
  local code=0
  on "$@" || code=$?
  [ "$code" = "$want" ] || { echo "expected exit $want, got $code" >&2; exit 1; }
  echo "(exit $code, as expected)"
}
# quiet <machine> <args...>: the same, output only.
quiet() {
  local m="$1"; shift
  local human=alice; [ "$m" = desk ] && human=bob
  ( cd "$WORK/$m" && MATYAN_HOME="$WORK/home-$m" MATYAN_MACHINE="$m" MATYAN_HUMAN="$human" \
      "$MATYAN" "$@" )
}
id_of() { quiet "$1" list --all --json | python3 -c "import json,sys; print([t['id'] for t in json.load(sys.stdin)['tickets'] if t['title']==sys.argv[1]][-1])" "$2"; }

# ---------------------------------------------------------------------------------------
step "1. A bare remote, the laptop connects its code repo"
git init -q --bare "$WORK/remote.git"
git init -q "$WORK/laptop"
( cd "$WORK/laptop" && echo "# demo" > README.md && git add README.md && git commit -qm "Initial commit" \
  && git remote add origin "$WORK/remote.git" && git push -q origin main )
on laptop init --prefix mt --project demo
( cd "$WORK/laptop" && git add .matyan.toml && git commit -qm "Connect to Matyan" && git push -q origin main )
on laptop create "Design the sync report" -p 1 -l m3
on laptop create "Write the gate tests" -p 2 -l m3
on laptop status
on laptop sync
on laptop status

step "The desk clones the code repo and syncs"
git clone -q "$WORK/remote.git" "$WORK/desk"
on desk trust --yes
on desk sync
on desk list
REPORT="$(id_of desk "Design the sync report")"

step "2. Both change the same ticket at the same time"
on laptop update "$REPORT" -p 0
on desk update "$REPORT" -p 3
on laptop sync
on desk sync
on laptop sync
echo "the same conflict on both machines:"
on laptop conflicts
on desk conflicts
CF="$(quiet desk conflicts --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["conflicts"][0]["id"])')"
step "The desk resolves it; after sync the laptop sees it resolved"
on desk resolve "$CF" --pick a
on desk sync
on laptop sync
on laptop inbox
on laptop show "$REPORT" --notes none

step "3. A claim on both machines while offline: the earlier one wins"
TESTS="$(id_of laptop "Write the gate tests")"
on laptop claim "$TESTS"
sleep 0.05
on desk claim "$TESTS"
on laptop sync
on desk sync
on laptop sync
on desk show "$TESTS" --notes none

step "4. Someone edits a change file on the remote by hand"
git clone -q -b matyan-data "$WORK/remote.git" "$WORK/tamper"
( cd "$WORK/tamper" && f="$(ls ops/*/*.json | sort | head -1)" && sed -i.bak 's/"v":1/"v":1 /' "$f" && rm -f "$f.bak" \
  && git commit -qam "edit a change by hand" && git push -q origin matyan-data && echo "tampered with $f" )
on_fail 8 desk sync     # E_REMOTE_INVALID: nothing is merged
on_fail 6 desk doctor   # its FAIL line explains why
on desk status
echo "local work goes on:"
on desk create "Still works offline from the remote"
step "The remote is fixed with a normal commit; the next sync merges"
( cd "$WORK/tamper" && git revert --no-edit HEAD >/dev/null && git push -q origin matyan-data )
on desk sync
on laptop sync
on laptop list
on laptop status
on desk status

step "5. Repo mode: tickets in a separate data repo"
git init -q --bare "$WORK/tickets.git"
mkdir -p "$WORK/laptop-web"
( cd "$WORK/laptop-web" && MATYAN_HOME="$WORK/home-laptop" MATYAN_MACHINE=laptop MATYAN_HUMAN=alice \
    "$MATYAN" init --data "repo:$WORK/tickets.git#web" --prefix wb --project web )
( cd "$WORK/laptop-web" && MATYAN_HOME="$WORK/home-laptop" MATYAN_MACHINE=laptop MATYAN_HUMAN=alice \
    "$MATYAN" create "Kept in the data repo" >/dev/null \
  && MATYAN_HOME="$WORK/home-laptop" MATYAN_MACHINE=laptop MATYAN_HUMAN=alice "$MATYAN" sync )
echo "the data repo now holds:"; git --git-dir="$WORK/tickets.git" ls-tree -r --name-only main | sed 's/^/  /'

step "The code repos were never touched"
( cd "$WORK/laptop" && echo "laptop: $(git branch --show-current), status '$(git status --porcelain)'" )
( cd "$WORK/desk" && echo "desk:   $(git branch --show-current), status '$(git status --porcelain)'" )
echo "git log matyan-data on the remote:"; git --git-dir="$WORK/remote.git" log --oneline matyan-data | head -12

step "M3 demo OK"
