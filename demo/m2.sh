#!/usr/bin/env bash
# M2 demo: agents work through `matyan mcp` on one machine. Builds the binary, then in a temp
# directory:
#   1. the human creates a dir-mode project and a few tickets with the CLI;
#   2. agent session A (`matyan mcp`, JSON-RPC over stdio) resumes, takes work with
#      next {claim:true}, logs progress and files discovered work;
#   3. agent session B, running at the same time, is refused the same ticket (E_CLAIMED);
#   4. A hands off and releases; a new session C resumes and finds the handoff;
#   5. C asks the human; the human answers with the CLI; C gets the `answered` notice;
#   6. the MCP text of `get` is byte for byte the CLI twin's `show --compact`;
#   7. the size of each response, in tokens (characters / 4).
# Everything happens under a temporary MATYAN_HOME; nothing outside it is touched.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

cargo build --quiet -p matyan-cli 2>/dev/null || cargo build -p matyan-cli
# The binary cargo just built: CARGO_TARGET_DIR moves it.
MATYAN="${CARGO_TARGET_DIR:-target}/debug/matyan"
case "$MATYAN" in /*) ;; *) MATYAN="$PWD/$MATYAN" ;; esac

WORK="$(mktemp -d "${TMPDIR:-/tmp}/matyan-m2.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
export MATYAN_HOME="$WORK/home" MATYAN_MACHINE=laptop MATYAN_HUMAN=ghevond
# The human's commands run as the human, even when started from an agent's shell.
unset CLAUDECODE MATYAN_AGENT MATYAN_SESSION MATYAN_MODEL MATYAN_MANIFEST

step() { printf '\n\033[1m== %s\033[0m\n' "$*"; }
run() {
  printf '$ matyan'
  for a in "$@"; do case "$a" in *[[:space:]]*) printf ' "%s"' "$a" ;; *) printf ' %s' "$a" ;; esac; done
  printf '\n'
  "$MATYAN" "$@"
}
id_of() { "$MATYAN" list --all --json | python3 -I -c "import json,sys; t=[x['id'] for x in json.load(sys.stdin)['tickets'] if x['title']==sys.argv[1]]; print(t[-1])" "$1"; }

# The JSON-RPC driver: one `matyan mcp` process per session, newline-delimited JSON on its
# stdin and stdout. It prints each call and the response text, and records token sizes.
cat > "$WORK/mcp.py" <<'PY'
import json, os, subprocess, sys

SIZES = []

class Session:
    def __init__(self, name, session, cwd):
        env = dict(os.environ, MATYAN_SESSION=session)
        self.name = name
        self.p = subprocess.Popen([os.environ["MATYAN"], "mcp"], cwd=cwd, env=env,
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.id = 0
        r = self.request("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                        "clientInfo": {"name": "claude-code", "version": "1"}})
        self.notify("notifications/initialized")
        self.init = r["result"]

    def send(self, msg):
        self.p.stdin.write(json.dumps(msg) + "\n")
        self.p.stdin.flush()

    def notify(self, method):
        self.send({"jsonrpc": "2.0", "method": method})

    def request(self, method, params):
        self.id += 1
        self.send({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params})
        while True:
            msg = json.loads(self.p.stdout.readline())
            if msg.get("id") == self.id:
                return msg

    def call(self, tool, args=None, show=True):
        r = self.request("tools/call", {"name": tool, "arguments": args or {}})
        res = r["result"]
        text = res["content"][0]["text"]
        tokens = (len(text) + 3) // 4
        SIZES.append((self.name, tool, tokens))
        if show:
            flag = "  (isError)" if res.get("isError") else ""
            print(f"\n[{self.name}] {tool} {json.dumps(args or {})}{flag}")
            print("\n".join("  " + l for l in text.splitlines()))
        return text

    def close(self):
        self.p.stdin.close()
        self.p.wait(timeout=10)

def ticket_of(text):
    return text.split()[1]

cwd = sys.argv[1]
step = sys.argv[2]
state_file = os.path.join(os.environ["WORK"], "state.json")
state = json.load(open(state_file)) if os.path.exists(state_file) else {}

if step == "work":
    a = Session("A", "a1", cwd)
    tools = a.request("tools/list", {})["result"]
    size = len(json.dumps(tools, separators=(",", ":"))) + len(a.init["instructions"])
    print(f"tools/list + instructions: {size} chars, ~{(size + 3) // 4} tokens (budget 2500)")
    a.call("resume", {"model": "claude-opus-5-5"})
    a.call("next")
    text = a.call("next", {"claim": True})
    t = text.splitlines()[0].split()[1]
    state["ticket"] = t
    b = Session("B", "b1", cwd)
    b.call("claim", {"id": t})
    b.close()
    a.call("comment", {"id": t, "body": "Generation done; skew warning next.", "kind": "worklog"})
    a.call("create", {"title": "Warn on clock skew in matyan status", "priority": 3,
                      "labels": ["core"], "discovered_from": t})
    a.call("handoff", {"id": t, "body": "Done: generation under the lock, tests.\n"
                       "Next: skew warning in doctor.\nFiles: crates/matyan-core/src/hlc.rs",
                       "release": True})
    a.call("sync")
    a.close()
    c = Session("C", "c1", cwd)
    c.call("resume")
    text = c.call("ask_human", {"question": "Should matyan status warn about clock skew, or only matyan doctor?",
                                "options": ["status and doctor", "doctor only"], "ticket": t})
    q = text.split()[1]
    # The human answers from a terminal while session C keeps working.
    human = {k: v for k, v in os.environ.items()
             if k not in ("MATYAN_AGENT", "MATYAN_SESSION", "CLAUDECODE", "MATYAN_MODEL")}
    for args in (["inbox"], ["answer", q, "--option", "2"]):
        print("\n$ matyan " + " ".join(args))
        out = subprocess.run([os.environ["MATYAN"], *args], cwd=cwd, env=human,
                             capture_output=True, text=True, check=True).stdout
        print(out.rstrip())
    c.call("next", {"limit": 1})
    c.close()
elif step == "twin":
    a = Session("A", "a1", cwd)
    a.call("next", {"limit": 1}, show=False)  # deliver anything pending first
    text = a.call("get", {"id": state["ticket"]}, show=False)
    a.close()
    open(os.path.join(os.environ["WORK"], "mcp_get.txt"), "w").write(text + "\n")
elif step == "sizes":
    pass

json.dump(state, open(state_file, "w"))
if SIZES:
    sizes = json.load(open(os.path.join(os.environ["WORK"], "sizes.json"))) if os.path.exists(os.path.join(os.environ["WORK"], "sizes.json")) else []
    json.dump(sizes + SIZES, open(os.path.join(os.environ["WORK"], "sizes.json"), "w"))
if step == "sizes":
    sizes = json.load(open(os.path.join(os.environ["WORK"], "sizes.json")))
    print(f"{'session':<8} {'tool':<10} {'tokens':>6}")
    for s, tool, n in sizes:
        print(f"{s:<8} {tool:<10} {n:>6}")
PY
export MATYAN WORK

# ---------------------------------------------------------------------------------------
step "1. The human creates a project and tickets"
mkdir -p "$WORK/matyan" && cd "$WORK/matyan"
run init --data dir:.matyan-data --prefix mt
run create "HLC generation and clock-skew warning" -p 0 -l core -d "Generate HLCs under the write lock.
- [ ] generation under the write lock
- [ ] skew warning in doctor and status"
run create "Merge3 test vectors" -p 1 -l core
run create "CLI list and show output" -p 2
run config set context '"Run cargo test --workspace before every commit."'

step "2-5. Agent sessions over MCP (JSON-RPC on stdio); the human answers in between"
python3 -I "$WORK/mcp.py" "$WORK/matyan" work
TICKET="$(python3 -I -c "import json,sys; print(json.load(open(sys.argv[1]))['ticket'])" "$WORK/state.json")"

step "6. The MCP get is the CLI twin's show --compact, byte for byte"
python3 -I "$WORK/mcp.py" "$WORK/matyan" twin
MATYAN_AGENT=claude-code MATYAN_SESSION=a1 "$MATYAN" show "$TICKET" --compact > "$WORK/cli_show.txt"
cat "$WORK/mcp_get.txt"
if cmp -s "$WORK/mcp_get.txt" "$WORK/cli_show.txt"; then
  echo "identical: matyan mcp get == matyan show --compact"
else
  echo "DIFFERENT:"; diff "$WORK/mcp_get.txt" "$WORK/cli_show.txt"; exit 1
fi

step "7. Response sizes (tokens = characters / 4)"
python3 -I "$WORK/mcp.py" "$WORK/matyan" sizes
