#!/usr/bin/env bash
# M6 demo: the terminal UI. Builds the binary, then seeds a project in a temporary directory:
#   - tickets in every column, one waiting on a dependency, one in review, one claimed by an
#     agent, and closed ones hidden behind `.`;
#   - a question from an agent in the inbox;
#   - two conflicts from a simulated second machine (a copy of the project whose change file
#     is copied back by hand: this demo's project keeps its data in a `dir:` location, which
#     has no sync): a priority and an overlapping description edit.
# Then it prints a walkthrough of the keys and starts `matyan ui` when run in a terminal
# (pass --no-ui to only seed and print). Everything happens under a temporary MATYAN_HOME;
# the directory is kept so the UI can be opened again, and the script prints how to remove it.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

START_UI=1
[ "${1:-}" = "--no-ui" ] && START_UI=0

cargo build --quiet -p matyan-cli 2>/dev/null || cargo build -p matyan-cli
# The binary cargo just built: CARGO_TARGET_DIR moves it.
MATYAN="${CARGO_TARGET_DIR:-target}/debug/matyan"
case "$MATYAN" in /*) ;; *) MATYAN="$PWD/$MATYAN" ;; esac

WORK="$(mktemp -d "${TMPDIR:-/tmp}/matyan-m6.XXXXXX")"
export MATYAN_HOME="$WORK/home" MATYAN_MACHINE=laptop MATYAN_HUMAN=alice
# The demo runs as the human, even when started from an agent's shell.
unset CLAUDECODE MATYAN_AGENT MATYAN_SESSION MATYAN_MODEL MATYAN_MANIFEST

step() { printf '\n\033[1m== %s\033[0m\n' "$*"; }
quiet() { "$MATYAN" "$@" >/dev/null; }
# The ID of the newest ticket with this title.
id_of() { "$MATYAN" list --all --json | python3 -c "import json,sys; t=[x['id'] for x in json.load(sys.stdin)['tickets'] if x['title']==sys.argv[1]]; print(t[-1])" "$1"; }
agent() { MATYAN_AGENT=claude-code MATYAN_SESSION=k3m9x2tw "$MATYAN" "$@" >/dev/null; }

step "Seeding a project in $WORK/matyan"
mkdir -p "$WORK/matyan" && cd "$WORK/matyan"
quiet init --data dir:.matyan-data --prefix mt --project matyan
quiet config set human_only '["done"]'

quiet create "Merge3 test vectors from format.md 8.5" -p 1 -l core
quiet create "CLI list and show" -p 2 -l cli
quiet create "Index schema and merge bookkeeping" -p 1 -l core -s review
SCHEMA="$(id_of "Index schema and merge bookkeeping")"
quiet create "Import tasks" -p 3 --dep "$SCHEMA"
quiet create "Fold engine with conflicts" -p 1 -l core
FOLD="$(id_of "Fold engine with conflicts")"
quiet create "Warn on clock skew" -p 3 -s blocked
SKEW="$(id_of "Warn on clock skew")"
quiet create "HLC generation and clock-skew warning" -p 0 -t task -l core -l m1 \
  -d "$(printf 'Generate HLCs as in format.md section 5, under the write lock.\n- [ ] generation under the lock\n- [ ] skew warning in doctor and status\n')"
HLC="$(id_of "HLC generation and clock-skew warning")"
for t in "Canonical JSON" "Change IDs" "The fold" "Test vectors"; do
  quiet create "$t" -p 2 -s done
done
agent claim "$FOLD"
agent comment "$HLC" "Done: Hlc type, parse and format, ordering tests." --kind worklog
agent ask "Should matyan status warn about clock skew, or only matyan doctor?" \
  -o "status and doctor" -o "doctor only" --ticket "$SKEW"
echo "  $("$MATYAN" list --all --json | python3 -c 'import json,sys; print(len(json.load(sys.stdin)["tickets"]))') tickets, 1 ask"

step "A second machine (simulated with a copy) edits $HLC at the same time"
cp -R "$WORK/matyan" "$WORK/matyan-desk"
( cd "$WORK/matyan-desk" \
  && MATYAN_MACHINE=desk MATYAN_HUMAN=bob "$MATYAN" trust --yes >/dev/null \
  && MATYAN_MACHINE=desk MATYAN_HUMAN=bob "$MATYAN" update "$HLC" -p 2 -s review \
       --desc "$(printf 'Generate HLCs as in format.md section 5, under the write lock.\n- [ ] generation under the lock\n- [ ] skew warning in doctor only\n')" >/dev/null )
quiet update "$HLC" -s in_progress \
  --desc "$(printf 'Generate HLCs as in format.md section 5, under the write lock.\n- [ ] generation under the lock\n- [x] skew warning in doctor and status\n')"
echo "  copying the desk's new change files over (dir: data has no sync; branch mode syncs them):"
( cd "$WORK/matyan-desk/.matyan-data" && for f in ops/*/*.json; do
    [ -e "$WORK/matyan/.matyan-data/$f" ] || { mkdir -p "$WORK/matyan/.matyan-data/$(dirname "$f")"; cp "$f" "$WORK/matyan/.matyan-data/$f"; echo "    $f"; }
  done )
rm -rf "$WORK/matyan-desk"
"$MATYAN" inbox

cat <<EOF

$(printf '\033[1m== Walkthrough\033[0m')
  Board      h j k l move, Enter open, ] [ next or previous status, m move menu,
             p then 0-4 priority, C claim, n new ticket, . show DONE, / filter (l:core, !)
  Ticket     e description in \$EDITOR, t title, c comment, R review its conflicts, Tab sections
  Inbox      i; Enter on the ask: 1-9 picks an option, Enter saves; a approves a ticket in
             review (done is human-only: run as an agent, MATYAN_AGENT=x, and it is refused)
  Conflicts  !; o ours, t theirs, m keep merged, e edit (the description opens with markers),
             D delete, u undo, v switches the description view, w saves one change per ticket
  Anywhere   s sync (not available for dir: data), r refresh, ? help, q back or quit

Run it again:
  cd $WORK/matyan && MATYAN_HOME=$WORK/home MATYAN_MACHINE=laptop MATYAN_HUMAN=alice $MATYAN ui
  (or: matyan ui --inbox, matyan ui --conflicts, matyan ui --ticket $HLC)
Remove it:
  rm -rf $WORK
EOF

if [ "$START_UI" = 1 ] && [ -t 0 ] && [ -t 1 ]; then
  "$MATYAN" ui
fi
