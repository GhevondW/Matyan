# Matyan

Matyan (Armenian for "record book", as in Matenadaran) is an open-source, agent-first ticket tracker that stores its data in git. It is built for one person running many AI agents across several projects and machines: agents find ready work, claim it with a lease, leave handoff notes that survive new sessions and context compaction, and put the questions only a human can answer into the human's inbox. Agents use it through MCP or the CLI; the human uses the CLI and a terminal UI.

Git is the only storage and transport. There is no database server, no daemon and no hosted backend. Every change is a new, immutable, content-addressed file, so git merges never conflict, and the state is a deterministic fold over all the files: two machines with the same files reach the same state, whatever order the files arrived in. Concurrent edits on two machines are merged by per-field rules and flagged as conflicts for review. Sync is explicit (`matyan sync`): commit, fetch, a validity gate that refuses bad incoming data, a union merge, push. A local SQLite index and generated Markdown views are caches that can always be rebuilt.

## Status

Version 0.1.0. Every milestone of [docs/plan.md](docs/plan.md) is implemented, M0 to M6: the data format and fold, the CLI, the MCP server, sync between machines, the agent workflow, the import of task files, and the TUI. CI runs every test on Linux (x86_64 and aarch64, glibc and musl), macOS and Windows, and each tag `v<version>` publishes release binaries for the five targets below. Matyan tracks its own development on its `matyan-data` branch ([T-0070](tasks/T-0070-matyan-tracks-itself.md)). The specs, the plan and every ADR are accepted.

## Install

Matyan is one binary and needs git 2.31 or later to run. On Linux or macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/GhevondW/Matyan/main/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/GhevondW/Matyan/main/install.ps1 | iex
```

The installer downloads the archive for your OS and CPU from the [latest release](https://github.com/GhevondW/Matyan/releases/latest), checks it against the release's `SHA256SUMS`, and copies the binary into `~/.local/bin` without sudo; it tells you if that directory is not on your PATH yet. Environment variables change that: `MATYAN_VERSION` installs another version and `MATYAN_INSTALL_DIR` another directory, as in `curl -fsSL .../install.sh | MATYAN_VERSION=0.1.0 sh`.

To install by hand, download `matyan-<version>-<target>.tar.gz` (`.zip` on Windows) and `SHA256SUMS` from the release, check the archive with `sha256sum -c --ignore-missing SHA256SUMS` (`shasum -a 256 -c --ignore-missing SHA256SUMS` on macOS), and copy the `matyan` binary inside it to a directory on your PATH. The targets are `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl` (static binaries for any Linux distribution), `aarch64-apple-darwin` (Apple silicon), `x86_64-apple-darwin` (Intel Macs) and `x86_64-pc-windows-msvc`. On macOS, a binary downloaded with a browser is quarantined; `xattr -d com.apple.quarantine matyan` clears that (the installer downloads with curl, so it does not need this).

To build from source instead, with Rust 1.100 or later:

```sh
git clone https://github.com/GhevondW/Matyan && cd Matyan
cargo install --locked --path crates/matyan-cli
```

This installs the `matyan` binary into `~/.cargo/bin`; `--locked` builds with the exact dependency versions of `Cargo.lock`. Inside the repository, `rust-toolchain.toml` pins Rust 1.100.1, which rustup installs on first use. `cargo install --git` does not work for this repository: it uses SHA-256 object IDs, which cargo's git client cannot fetch.

## Quick start

In a code repository, `matyan init` connects it to Matyan in branch mode: the tickets live on an orphan branch, `matyan-data`, that Matyan writes with git plumbing and never checks out, so your work tree, index and code history are untouched.

```console
$ cd ~/src/myapp
$ matyan init --prefix ma
initialized project myapp (prefix ma)
  manifest  /Users/me/src/myapp/.matyan.toml
  data      branch:matyan-data (new, empty); remote origin
  trusted   yes (created on this machine)
Commit the manifest so other clones find the project, then publish the data branch:
  git add .matyan.toml && git commit -m "Connect to Matyan"
  matyan sync
$ git add .matyan.toml && git commit -m "Connect to Matyan"
$ matyan create "Parse the config file" -p 1
created ma-8ahk5  Parse the config file
$ matyan create "Warn on unknown keys" --dep ma-8ahk5
created ma-2srpq  Warn on unknown keys
$ matyan next
ID        STATUS  P  FLAGS  HELD BY  TITLE
ma-8ahk5  todo    1                  Parse the config file
1 ready
$ matyan claim ma-8ahk5
claimed ma-8ahk5 (status todo->in_progress, lease 30m, local until sync)
$ matyan handoff ma-8ahk5 "Done: parser. Next: error messages." --release
handoff saved on ma-8ahk5; released (status in_progress->todo)
$ matyan sync
committed 4 changes (e65b06c)
pushed
```

Ticket IDs are random. Other useful commands: `matyan list`, `matyan show <id>`, `matyan update <id> -s done`, `matyan inbox`, `matyan status`, `matyan doctor`, and `matyan ui` for the TUI. `matyan help <command>` shows every flag; [docs/spec/cli.md](docs/spec/cli.md) has the details. On another machine, clone the code repo and run any `matyan` command: the first one asks you to trust the project (`matyan trust`), because a project's settings can carry instructions to agents.

### From Claude Code

Register the MCP server in `.mcp.json` at the root of the repository:

```json
{"mcpServers":{"matyan":{"command":"matyan","args":["mcp"]}}}
```

Add `matyan prime` as a SessionStart hook, for example in `.claude/settings.json`:

```json
{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"matyan prime --hook"}]}]}}
```

`prime` prints a short snapshot (at most 600 tokens) into the agent's context: the tickets it holds with their latest handoff, ready work, the inbox counts and the project context. With `--hook` it also gives the session's later shell commands one agent identity. An agent with a shell can use the CLI instead of MCP; every MCP tool has a CLI twin ([cli.md](docs/spec/cli.md) section 7), and the CLI writes as the agent `claude-code` when `CLAUDECODE=1` is set.

Give agents the skill [`.claude/skills/matyan/`](.claude/skills/matyan/SKILL.md): the session loop (prime, claim, comment, ask, handoff, sync), the rules that keep parallel agents out of each other's way, and a reference of every tool, command, output format and error. Claude Code loads it by itself in this repository. For your other repositories, link it into your personal skills once:

```sh
ln -s "$PWD/.claude/skills/matyan" ~/.claude/skills/matyan
```

This repository ships all three: [`.mcp.json`](.mcp.json), [`.claude/settings.json`](.claude/settings.json) with the hook, and the skill.

## Where the data lives

A repository is connected when it has a `.matyan.toml` at its root, found by walking up from the current directory like `.git`. The manifest names one of three data locations, which all use the same format:

| `--data` | Where the change files are | Sync |
|---|---|---|
| `branch:<name>` (default in a git work tree: `branch:matyan-data`) | An orphan branch of the code repository, written with git plumbing and never checked out; the files sit in `.git/matyan/data/`. | With `branch.<name>.remote`, else `origin`, else the only remote. |
| `repo:<url>#<path>` | A separate data repository that holds many projects, with a bare clone under `~/.matyan/repos/`. A code repository's manifest can point to it. | With the data repository's `origin`. |
| `dir:<path>` | A plain directory next to the manifest. | None. |

The SQLite index, the generated views (`.matyan/views/` in each work tree) and the trust store are local to the machine and never committed ([runtime.md](docs/spec/runtime.md) section 2).

## Documentation

| Document | Contents |
|---|---|
| [docs/BRIEF.md](docs/BRIEF.md) | The brief: what Matyan is for, the phases, the product decisions. |
| [docs/spec/format.md](docs/spec/format.md) | The data format: manifest, change files, HLC, merge rules, the fold, views, versioning. |
| [docs/spec/runtime.md](docs/spec/runtime.md) | Processes, local state, locks, the SQLite index, the git layer, sync, crash safety, failure modes. |
| [docs/spec/mcp.md](docs/spec/mcp.md) | The twelve agent tools over MCP. |
| [docs/spec/cli.md](docs/spec/cli.md) | Every command, its flags and output. |
| [docs/spec/ui.md](docs/spec/ui.md) | The TUI. |
| [docs/adr/](docs/adr/README.md) | Architecture decision records. |
| [docs/architecture/ARCHITECTURE.md](docs/architecture/ARCHITECTURE.md) | The architecture in one place, and what is still open. |
| [docs/architecture/prior-art.md](docs/architecture/prior-art.md) | Beads, Backlog.md, git-bug and others: what to copy and what to avoid. |
| [docs/plan.md](docs/plan.md) | Milestones, tasks and their status. |
| [tasks/](tasks/BOARD.md) | Task files, the board and the session log, until Matyan tracks itself. |
| [demo/](demo/README.md) | One checkpoint demo per milestone. |

## Development

```sh
cargo test --workspace                                      # every test
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo bench -p matyan-engine --bench costs                  # the costs of runtime.md section 6, measured
python3 -I tools/refimpl/vectors.py verify                  # golden test vectors, Python reference model
demo/m3.sh                                                  # a checkpoint demo (demo/README.md)
```

CI runs the same checks on Linux, macOS and Windows. The workspace has eight crates under `crates/` around a pure core, `matyan-core`, which does no IO ([ARCHITECTURE.md](docs/architecture/ARCHITECTURE.md)). This repository uses SHA-256 object IDs. How we work is in [CLAUDE.md](CLAUDE.md) and [tasks/README.md](tasks/README.md).

## License

MIT, see [LICENSE](LICENSE).
