#!/bin/sh
# Builds a throwaway code repo connected to Matyan (branch mode) with a local bare remote, with
# main tracking origin/main as in a clone.
#   sh make-fixture.sh <dir>
# <dir> must not exist, be empty, or be a fixture this script made before (it holds the marker
# file below); anything else is refused, never deleted. Uses $MATYAN, else `matyan` on PATH.
# Machine state (trust, config) goes to $MATYAN_HOME, by default <dir>/matyan-home, so the
# fixture never touches ~/.matyan.
set -eu
[ $# -eq 1 ] || { echo "usage: sh make-fixture.sh <dir>" >&2; exit 2; }
MARKER=.matyan-skill-test-fixture
M=${MATYAN:-matyan}
command -v "$M" >/dev/null || { echo "make-fixture: $M not found (set MATYAN or put matyan on PATH)" >&2; exit 2; }
if [ -e "$1" ]; then
  [ -d "$1" ] || { echo "make-fixture: $1 is not a directory" >&2; exit 2; }
  if [ -n "$(ls -A "$1")" ] && [ ! -f "$1/$MARKER" ]; then
    echo "make-fixture: $1 is not empty and is not a fixture; refusing to delete it" >&2; exit 2
  fi
  rm -rf "$1"
fi
mkdir -p "$1"; D=$(cd "$1" && pwd -P)
: > "$D/$MARKER"
export MATYAN_HOME=${MATYAN_HOME:-$D/matyan-home}
cd "$D"
git init -q --bare remote.git
git init -q -b main app; cd app
git config user.name Fixture; git config user.email fixture@example.invalid
cat > greet.py <<'PY'
def farewell(name):
    return f"Goodby, {name}!"
PY
cat > test_greet.py <<'PY'
from greet import farewell

def test_farewell():
    assert farewell("Ana").startswith("Goodby")
PY
git add . && git commit -qm "Initial code"
git remote add origin "$D/remote.git" && git push -q -u origin main
unset CLAUDECODE MATYAN_AGENT MATYAN_SESSION MATYAN_MODEL
"$M" init --prefix gr -y >/dev/null
git add .matyan.toml && git commit -qm "Connect to Matyan" && git push -q origin main
"$M" config set human_only '["done"]' -q
"$M" config set context 'Python 3, tests with pytest-style asserts (run: python3 -m pytest -q, or python3 test_greet.py if pytest is missing). Small commits.' -q
A=$("$M" create -q -p 1 -t task "Add greet(name)" -d 'Add greet(name) to greet.py returning "Hello, <name>!", with a test in test_greet.py. Open question for the human: should greet() also accept a title (Mr/Ms)? Not decided; do not guess.')
B=$("$M" create -q -p 2 -t task "Document greet() in README" --dep "$A" -d "Write a README.md usage section for greet().")
C=$("$M" create -q -p 0 -t task "Speed up farewell()" -d "Profile and optimize farewell().")
MATYAN_AGENT=codex MATYAN_SESSION=other123 "$M" claim "$C" -q >/dev/null
"$M" sync -q >/dev/null
echo "fixture ready: $D/app  tickets: $A $B $C(claimed by codex)"
